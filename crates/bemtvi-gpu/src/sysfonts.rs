//! The system font database: every installed face, as cosmic-text's `FontSystem`
//! shapes and falls back through it.
//!
//! Scanning for it is what a cold start of the GUI waited on: fontdb opens and parses
//! every font file the platform has (thousands of faces on a desktop Linux, close to a
//! gigabyte of files), which takes over a second when they aren't in the page cache,
//! and nothing can be drawn before it, since the cell size comes from the font. So the
//! scan's result is cached (each face's file, index, names, style, weight, stretch and
//! whether it's monospaced, plus the generic families), and a start restores the
//! database from that without opening a single font file.
//!
//! A cache can be stale: a font installed or removed since. Rather than guess from
//! directory times which of the platform's font directories (fontconfig's, on Linux)
//! to watch, a start trusts the cache *provisionally* and a real scan verifies it off
//! the UI thread ([`verify_font_db`]); when that finds a difference, the cache is
//! rewritten and the renderer takes the fresh database and repaints. Two cases can't
//! wait for that: a configured font the cache doesn't know is scanned for at once
//! (else the start would call an installed font missing), and a configured font a scan
//! didn't find is remembered as absent, so a misspelt `--font` costs one scan, not one
//! per start.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread::JoinHandle;

use glyphon::cosmic_text::fontdb::{
    Database, FaceInfo, Family, Language, Source, Stretch, Style, Weight, ID,
};
use rmpv::Value;

/// Names the cache's layout; a cache written in another one is scanned over.
const FORMAT: &str = "bemtvi-fontdb-1";

/// A font database, and whether it is only the cache's word ([`load_font_db`]).
pub struct LoadedFonts {
    pub db: Database,
    /// Restored from the cache, so not yet checked against the installed fonts: see
    /// [`verify_font_db`].
    pub provisional: bool,
}

/// The font database at the start of a session: restored from `cache` when there is
/// one, else (no cache, a damaged one, or a font in `required` it doesn't know) from
/// `scan`, whose result is then saved to `cache`. `required` names the families the
/// renderer is configured to use, matched case-insensitively.
///
/// With no `cache` path (nowhere to keep one), every call scans.
pub fn load_font_db(
    cache: Option<&Path>,
    required: &[String],
    scan: impl FnOnce() -> Database,
) -> LoadedFonts {
    let saved = cache.and_then(read_cache);
    if let Some(saved) = &saved {
        let db = saved.to_db();
        let unknown = required
            .iter()
            .any(|name| !installed(&db, name) && !saved.absent.contains(&name.to_lowercase()));
        if !unknown {
            return LoadedFonts {
                db,
                provisional: true,
            };
        }
    }
    let db = scan();
    if let Some(cache) = cache {
        // What's still missing after a real scan is absent: remembered, so the next
        // start doesn't scan for it again (verification still finds it once it's
        // installed, like any new font).
        let mut absent: Vec<String> = saved.map(|s| s.absent).unwrap_or_default();
        absent.extend(required.iter().map(|name| name.to_lowercase()));
        absent.retain(|name| !installed(&db, name));
        absent.sort();
        absent.dedup();
        write_cache(cache, &Snapshot::of(&db, absent));
    }
    LoadedFonts {
        db,
        provisional: false,
    }
}

/// Check `current` (a database [`load_font_db`] restored from `cache`) against a real
/// `scan`: `None` when the cache was right, else the scanned database, which is then
/// saved to `cache` for the next start.
pub fn verify_font_db(
    cache: Option<&Path>,
    current: &Database,
    scan: impl FnOnce() -> Database,
) -> Option<Database> {
    let db = scan();
    let absent: Vec<String> = cache
        .and_then(read_cache)
        .map(|s| s.absent)
        .unwrap_or_default()
        .into_iter()
        .filter(|name| !installed(&db, name))
        .collect();
    let fresh = Snapshot::of(&db, absent);
    if fresh.same_fonts(&Snapshot::of(current, Vec::new())) {
        return None;
    }
    if let Some(cache) = cache {
        write_cache(cache, &fresh);
    }
    Some(db)
}

/// Whether a face in `db` is of the family `name` (case-insensitively, the way the
/// font list resolves its names).
fn installed(db: &Database, name: &str) -> bool {
    db.faces()
        .any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)))
}

/// The generic families, in the order the cache keeps their names.
const GENERICS: [Family<'static>; 5] = [
    Family::Serif,
    Family::SansSerif,
    Family::Cursive,
    Family::Fantasy,
    Family::Monospace,
];

/// One face, as the cache keeps it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Face {
    path: String,
    index: u32,
    /// Each name, and whether it's the English (US) one. fontdb keeps the name's
    /// language, but only to put the English name first while parsing; nothing reads
    /// it after, so that is all the cache keeps of it.
    families: Vec<(String, bool)>,
    post_script_name: String,
    style: u8,
    weight: u16,
    stretch: u16,
    monospaced: bool,
}

/// What the cache holds: the faces in the order the scan found them (the order
/// fontdb's queries see them in), the generic families' names, and the configured
/// families the last scan didn't find.
struct Snapshot {
    faces: Vec<Face>,
    generics: Vec<String>,
    absent: Vec<String>,
}

impl Snapshot {
    /// `db`'s faces. A face held in memory rather than in a file (which a system scan
    /// never makes) has nothing to cache, and a path that isn't UTF-8 has no spelling
    /// in the cache: both are left out, which makes the cache disagree with every scan
    /// and so never be trusted ([`write_cache`] doesn't write one).
    fn of(db: &Database, absent: Vec<String>) -> Snapshot {
        let faces = db
            .faces()
            .filter_map(|f| {
                let path = match &f.source {
                    Source::File(path) | Source::SharedFile(path, _) => path.to_str()?,
                    Source::Binary(_) => return None,
                };
                Some(Face {
                    path: path.to_string(),
                    index: f.index,
                    families: f
                        .families
                        .iter()
                        .map(|(name, lang)| (name.clone(), *lang == Language::English_UnitedStates))
                        .collect(),
                    post_script_name: f.post_script_name.clone(),
                    style: match f.style {
                        Style::Normal => 0,
                        Style::Italic => 1,
                        Style::Oblique => 2,
                    },
                    weight: f.weight.0,
                    stretch: f.stretch.to_number(),
                    monospaced: f.monospaced,
                })
            })
            .collect();
        Snapshot {
            faces,
            generics: GENERICS
                .iter()
                .map(|g| db.family_name(g).to_string())
                .collect(),
            absent,
        }
    }

    /// Whether `self` and `other` hold the same faces and generic families, whatever
    /// order a scan found the faces in.
    fn same_fonts(&self, other: &Snapshot) -> bool {
        let sorted = |faces: &[Face]| {
            let mut faces = faces.to_vec();
            faces.sort();
            faces
        };
        self.generics == other.generics && sorted(&self.faces) == sorted(&other.faces)
    }

    fn to_db(&self) -> Database {
        let mut db = Database::new();
        for face in &self.faces {
            db.push_face_info(FaceInfo {
                id: ID::dummy(),
                source: Source::File(PathBuf::from(&face.path)),
                index: face.index,
                families: face
                    .families
                    .iter()
                    .map(|(name, english)| {
                        let lang = if *english {
                            Language::English_UnitedStates
                        } else {
                            Language::Unknown
                        };
                        (name.clone(), lang)
                    })
                    .collect(),
                post_script_name: face.post_script_name.clone(),
                style: match face.style {
                    1 => Style::Italic,
                    2 => Style::Oblique,
                    _ => Style::Normal,
                },
                weight: Weight(face.weight),
                stretch: stretch(face.stretch),
                monospaced: face.monospaced,
            });
        }
        for (generic, name) in GENERICS.iter().zip(&self.generics) {
            let name = name.clone();
            match generic {
                Family::Serif => db.set_serif_family(name),
                Family::SansSerif => db.set_sans_serif_family(name),
                Family::Cursive => db.set_cursive_family(name),
                Family::Fantasy => db.set_fantasy_family(name),
                _ => db.set_monospace_family(name),
            }
        }
        db
    }

    fn encode(&self) -> Value {
        let strings =
            |list: &[String]| Value::Array(list.iter().map(|s| Value::from(s.as_str())).collect());
        let faces = self
            .faces
            .iter()
            .map(|f| {
                Value::Array(vec![
                    Value::from(f.path.as_str()),
                    Value::from(f.index),
                    Value::Array(
                        f.families
                            .iter()
                            .map(|(name, english)| {
                                Value::Array(vec![
                                    Value::from(name.as_str()),
                                    Value::from(*english),
                                ])
                            })
                            .collect(),
                    ),
                    Value::from(f.post_script_name.as_str()),
                    Value::from(f.style),
                    Value::from(f.weight),
                    Value::from(f.stretch),
                    Value::from(f.monospaced),
                ])
            })
            .collect();
        Value::Array(vec![
            Value::from(FORMAT),
            strings(&self.generics),
            strings(&self.absent),
            Value::Array(faces),
        ])
    }

    /// The snapshot `value` encodes, or `None` for anything [`Self::encode`] didn't
    /// write (another layout, a truncated file).
    fn decode(value: &Value) -> Option<Snapshot> {
        let [format, generics, absent, faces] = value.as_array()?.as_slice() else {
            return None;
        };
        if format.as_str()? != FORMAT {
            return None;
        }
        let strings = |v: &Value| -> Option<Vec<String>> {
            v.as_array()?
                .iter()
                .map(|s| s.as_str().map(str::to_string))
                .collect()
        };
        let generics = strings(generics)?;
        if generics.len() != GENERICS.len() {
            return None;
        }
        let faces = faces
            .as_array()?
            .iter()
            .map(|face| {
                let [path, index, families, ps, style, weight, stretch, mono] =
                    face.as_array()?.as_slice()
                else {
                    return None;
                };
                let families = families
                    .as_array()?
                    .iter()
                    .map(|pair| match pair.as_array()?.as_slice() {
                        [name, english] => Some((name.as_str()?.to_string(), english.as_bool()?)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(Face {
                    path: path.as_str()?.to_string(),
                    index: u32::try_from(index.as_u64()?).ok()?,
                    families,
                    post_script_name: ps.as_str()?.to_string(),
                    style: u8::try_from(style.as_u64()?).ok()?,
                    weight: u16::try_from(weight.as_u64()?).ok()?,
                    stretch: u16::try_from(stretch.as_u64()?).ok()?,
                    monospaced: mono.as_bool()?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Snapshot {
            faces,
            generics,
            absent: strings(absent)?,
        })
    }
}

/// fontdb's stretch for its OpenType width class (`1` ultra-condensed … `9`
/// ultra-expanded).
fn stretch(class: u16) -> Stretch {
    match class {
        1 => Stretch::UltraCondensed,
        2 => Stretch::ExtraCondensed,
        3 => Stretch::Condensed,
        4 => Stretch::SemiCondensed,
        6 => Stretch::SemiExpanded,
        7 => Stretch::Expanded,
        8 => Stretch::ExtraExpanded,
        9 => Stretch::UltraExpanded,
        _ => Stretch::Normal,
    }
}

/// The snapshot saved at `path`; `None` when there's none or it can't be read as one.
fn read_cache(path: &Path) -> Option<Snapshot> {
    let bytes = std::fs::read(path).ok()?;
    let value = rmpv::decode::read_value(&mut bytes.as_slice()).ok()?;
    Snapshot::decode(&value)
}

/// Save `snapshot` at `path`, through a temporary file renamed over it, so a reader
/// (another GUI starting) never sees half of one. A failure says so on stderr: the
/// GUI still works, it only scans again next time.
fn write_cache(path: &Path, snapshot: &Snapshot) {
    let mut bytes = Vec::new();
    if let Err(e) = rmpv::encode::write_value(&mut bytes, &snapshot.encode()) {
        eprintln!("bemtvi-gpu: couldn't encode the font cache: {e}");
        return;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&tmp, &bytes))
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        eprintln!(
            "bemtvi-gpu: couldn't save the font cache at {}: {e}",
            path.display()
        );
    }
}

/// The installed fonts, scanned: what cosmic-text's `FontSystem::new` builds (0.19's
/// `new_with_fonts`), down to the generic families it names after the platform's.
pub(crate) fn scan_system_fonts() -> Database {
    let mut db = Database::new();
    db.load_system_fonts();
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    db
}

/// Read in, across a few threads, the parts of every face's file that the first
/// shaping reads one face after another on the UI thread. That's every face, not only
/// the configured ones: cosmic-text ranks all of them for each new set of attributes,
/// opening each face whose weight differs from the one asked for to look for a
/// variable `wght` axis (its `fvar` table), and reads the `GPOS`/`GSUB` script lists
/// of each monospaced face as the font system is built. A scan reads those pages as it
/// goes; restored from the cache instead, the first shaping would read them itself,
/// one at a time, which is most of a second when they aren't in the page cache.
fn read_ahead(db: &Database) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let faces: Vec<(&Path, u32, bool)> = db
        .faces()
        .filter_map(|f| match &f.source {
            Source::File(path) | Source::SharedFile(path, _) => {
                Some((path.as_path(), f.index, f.monospaced))
            }
            Source::Binary(_) => None,
        })
        .collect();
    let next = AtomicUsize::new(0);
    // Enough reads in flight to keep a disk busy, without crowding out the window
    // and the server starting up beside them.
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(&(path, index, monospaced)) =
                    faces.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let tables: &[&[u8; 4]] = if monospaced {
                        &[b"fvar", b"GPOS", b"GSUB"]
                    } else {
                        &[b"fvar"]
                    };
                    read_tables(path, index, tables);
                }
            });
        }
    });
}

/// Read face `index`'s table directory in the font file at `path`, then the start of
/// each of its `tables` (as much as a first shaping reads of them), and nothing else:
/// the reads are what put those pages in the page cache.
fn read_tables(path: &Path, index: u32, tables: &[&[u8; 4]]) {
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    // Only the bytes asked for: the kernel's read-ahead would read on past each one,
    // multiplying the reads by however many faces there are.
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: an advisory call on a descriptor this function owns.
        unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM) };
    }
    let read = |offset: u64, len: usize| -> Vec<u8> {
        let mut buf = vec![0; len];
        let n = read_at(&file, &mut buf, offset).unwrap_or(0);
        buf.truncate(n);
        buf
    };
    // The directory is near the start; a collection's face may need more than a page.
    let mut head = read(0, 4096);
    if ttf_parser::RawFace::parse(&head, index).is_err() {
        head = read(0, 256 * 1024);
    }
    let Ok(face) = ttf_parser::RawFace::parse(&head, index) else {
        return;
    };
    for record in face.table_records {
        if tables.contains(&&record.tag.to_bytes()) {
            read(
                u64::from(record.offset),
                (record.length as usize).min(64 * 1024),
            );
        }
    }
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

/// Where the font cache lives: the per-user cache directory.
fn cache_path() -> Option<PathBuf> {
    bemtvi_core::stdpath::cache_dir().map(|dir| dir.join("fonts.msgpack"))
}

/// The process's font database, shared by every renderer it builds: loaded once (by
/// [`preload_system_fonts`], or the first renderer), then verified once.
struct Shared {
    preload: Option<JoinHandle<LoadedFonts>>,
    /// The database the last renderer was built with, and whether it's provisional.
    latest: Option<(Database, bool)>,
    verification: Verification,
}

enum Verification {
    NotStarted,
    /// Running; these hear how it ended.
    Running(Vec<Waiter>),
    /// Ended: the scanned database, when it differed from the cache's.
    Done(Option<Database>),
}

type Waiter = Box<dyn FnOnce(Option<Database>) + Send>;

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    preload: None,
    latest: None,
    verification: Verification::NotStarted,
});

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Start loading the system fonts on a thread of their own, for the renderer an app
/// is about to build (its window takes a while to appear, and the server to start),
/// so it doesn't wait for them on the UI thread. `required` is the families it's
/// configured with (see [`load_font_db`]). Only the first call loads; a renderer built
/// without one loads them itself.
pub fn preload_system_fonts(required: Vec<String>) {
    let mut shared = shared();
    if shared.preload.is_some() || shared.latest.is_some() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("bemtvi-fonts".into())
        .spawn(move || load_system_fonts(&required));
    match spawned {
        Ok(handle) => shared.preload = Some(handle),
        Err(e) => eprintln!("bemtvi-gpu: couldn't start loading the fonts ahead: {e}"),
    }
}

/// The system fonts, from the cache when it knows the `required` families, with what
/// the first shaping will read of them read ahead.
fn load_system_fonts(required: &[String]) -> LoadedFonts {
    let loaded = load_font_db(cache_path().as_deref(), required, scan_system_fonts);
    if loaded.provisional {
        read_ahead(&loaded.db);
    }
    loaded
}

/// The system fonts for a new renderer configured with the `required` families: the
/// preloaded database (waiting for it if it isn't ready), else the one an earlier
/// renderer used, else loaded now.
pub(crate) fn system_fonts(required: &[String]) -> LoadedFonts {
    let preload = shared().preload.take();
    let loaded = match preload.map(JoinHandle::join) {
        Some(Ok(loaded)) => Some(loaded),
        Some(Err(_)) => {
            eprintln!("bemtvi-gpu: loading the fonts ahead panicked; loading them again");
            None
        }
        None => shared()
            .latest
            .as_ref()
            .map(|(db, provisional)| LoadedFonts {
                db: db.clone(),
                provisional: *provisional,
            }),
    };
    // A preload for other families, or an earlier renderer's database, may not know
    // this renderer's: `load_font_db` decides whether that needs a scan.
    let loaded = match loaded {
        Some(loaded)
            if !loaded.provisional || required.iter().all(|r| installed(&loaded.db, r)) =>
        {
            loaded
        }
        _ => load_system_fonts(required),
    };
    shared().latest = Some((loaded.db.clone(), loaded.provisional));
    loaded
}

/// Verify a provisional database (see [`verify_font_db`]) on a thread of its own,
/// once per process; `done` hears the outcome — the scanned database when it differs
/// from the cache's — whenever it's asked for, even after the verification ended.
pub(crate) fn verify_in_background(done: Waiter) {
    let mut state = shared();
    let current = match &mut state.verification {
        Verification::Done(outcome) => {
            let outcome = outcome.clone();
            drop(state);
            done(outcome);
            return;
        }
        Verification::Running(waiters) => {
            waiters.push(done);
            return;
        }
        Verification::NotStarted => match &state.latest {
            Some((db, true)) => db.clone(),
            // Nothing provisional to verify.
            _ => {
                drop(state);
                done(None);
                return;
            }
        },
    };
    state.verification = Verification::Running(vec![done]);
    drop(state);
    let spawned = std::thread::Builder::new()
        .name("bemtvi-fonts-verify".into())
        .spawn(move || {
            let outcome = verify_font_db(cache_path().as_deref(), &current, scan_system_fonts);
            finish_verification(outcome);
        });
    if let Err(e) = spawned {
        eprintln!("bemtvi-gpu: couldn't start checking the font cache: {e}");
        finish_verification(None);
    }
}

/// Record how the verification ended and tell everyone waiting on it.
fn finish_verification(outcome: Option<Database>) {
    let mut state = shared();
    match (&outcome, &mut state.latest) {
        (Some(db), latest) => *latest = Some((db.clone(), false)),
        (None, Some((_, provisional))) => *provisional = false,
        (None, None) => {}
    }
    let waiters =
        match std::mem::replace(&mut state.verification, Verification::Done(outcome.clone())) {
            Verification::Running(waiters) => waiters,
            _ => Vec::new(),
        };
    drop(state);
    for waiter in waiters {
        waiter(outcome.clone());
    }
}
