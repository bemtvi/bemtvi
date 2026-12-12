//! The system font database, restored from its cache instead of scanned (what makes a
//! cold `bemtvi-gui` start fast), and verified against a real scan afterwards.
//! Black-box and hermetic: the "system" is a temp dir holding the tiny fonts in
//! `tests/fonts/`, scanned by the closure each test hands in, and the cache is a file
//! in another temp dir.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use bemtvi_gpu::{load_font_db, verify_font_db};
use glyphon::cosmic_text::fontdb::{Database, Family, Style};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fonts")
        .join(name)
}

/// A font directory holding `fonts` (from the fixtures), and where its cache goes.
struct System {
    fonts: tempfile::TempDir,
    cache_dir: tempfile::TempDir,
}

impl System {
    fn with(fonts: &[&str]) -> System {
        let system = System {
            fonts: tempfile::tempdir().unwrap(),
            cache_dir: tempfile::tempdir().unwrap(),
        };
        for f in fonts {
            system.install(f);
        }
        system
    }

    fn install(&self, font: &str) {
        std::fs::copy(fixture(font), self.fonts.path().join(font)).unwrap();
    }

    fn uninstall(&self, font: &str) {
        std::fs::remove_file(self.fonts.path().join(font)).unwrap();
    }

    fn cache(&self) -> PathBuf {
        self.cache_dir.path().join("fonts.msgpack")
    }

    /// The scan the cache stands in for: the directory, read for real, with a
    /// generic monospace family named the way a platform's config would.
    fn scan(&self) -> Database {
        scan_dir(self.fonts.path())
    }
}

fn scan_dir(dir: &Path) -> Database {
    let mut db = Database::new();
    db.load_fonts_dir(dir);
    db.set_monospace_family("BtvTest Mono");
    db.set_cursive_family("BtvTest Second");
    db
}

/// A scan that must not happen.
fn no_scan() -> Database {
    panic!("the cache should have been used, not a scan");
}

/// Every face, as everything that reads the database sees it, in a stable order.
fn faces(db: &Database) -> Vec<String> {
    let mut faces: Vec<String> = db
        .faces()
        .map(|f| {
            let path = match &f.source {
                glyphon::cosmic_text::fontdb::Source::File(p) => p.display().to_string(),
                glyphon::cosmic_text::fontdb::Source::SharedFile(p, _) => p.display().to_string(),
                glyphon::cosmic_text::fontdb::Source::Binary(_) => "<binary>".to_string(),
            };
            let families: Vec<&str> = f.families.iter().map(|(n, _)| n.as_str()).collect();
            format!(
                "{path}#{} {families:?} ps={} {:?} w={} {:?} mono={}",
                f.index, f.post_script_name, f.style, f.weight.0, f.stretch, f.monospaced
            )
        })
        .collect();
    faces.sort();
    faces
}

fn has_family(db: &Database, family: &str) -> bool {
    db.faces()
        .any(|f| f.families.iter().any(|(n, _)| n == family))
}

#[test]
fn a_first_start_scans_and_saves_the_cache() {
    let system = System::with(&["BtvTestMono.ttf", "BtvTestSecond.ttf"]);
    let scans = Cell::new(0);
    let loaded = load_font_db(Some(&system.cache()), &[], || {
        scans.set(scans.get() + 1);
        system.scan()
    });
    assert_eq!(scans.get(), 1);
    assert!(!loaded.provisional, "a scan is the truth, not a guess");
    assert_eq!(faces(&loaded.db), faces(&system.scan()));
    assert!(
        system.cache().is_file(),
        "the scan is saved for the next start"
    );
}

#[test]
fn the_next_start_restores_the_scan_without_scanning() {
    let system = System::with(&[
        "BtvTestMono.ttf",
        "BtvTestMonoItalic.ttf",
        "BtvTestSecond.ttf",
        "BtvTestWide.ttf",
    ]);
    load_font_db(Some(&system.cache()), &[], || system.scan());

    let loaded = load_font_db(Some(&system.cache()), &[], no_scan);
    assert!(loaded.provisional, "a cache may be stale until verified");
    let scanned = system.scan();
    assert_eq!(faces(&loaded.db), faces(&scanned));
    assert!(loaded
        .db
        .faces()
        .any(|f| f.style == Style::Italic && f.families[0].0 == "BtvTest Mono"));
    // The generic families the platform named come back too.
    assert_eq!(loaded.db.family_name(&Family::Monospace), "BtvTest Mono");
    assert_eq!(loaded.db.family_name(&Family::Cursive), "BtvTest Second");
    // And a restored face is a real one: its file opens and parses.
    for face in loaded.db.faces() {
        let parsed = loaded.db.with_face_data(face.id, |data, index| {
            ttf_parser::Face::parse(data, index).is_ok()
        });
        assert_eq!(parsed, Some(true), "{:?}", face.families);
    }
}

#[test]
fn verifying_an_unchanged_cache_finds_nothing_new() {
    let system = System::with(&["BtvTestMono.ttf", "BtvTestSecond.ttf"]);
    load_font_db(Some(&system.cache()), &[], || system.scan());
    let loaded = load_font_db(Some(&system.cache()), &[], no_scan);
    assert!(verify_font_db(Some(&system.cache()), &loaded.db, || system.scan()).is_none());
}

#[test]
fn a_font_installed_since_the_cache_was_saved_is_found_by_verification() {
    let system = System::with(&["BtvTestMono.ttf"]);
    load_font_db(Some(&system.cache()), &[], || system.scan());
    system.install("BtvTestWide.ttf");

    let loaded = load_font_db(Some(&system.cache()), &[], no_scan);
    assert!(
        !has_family(&loaded.db, "BtvTest Wide"),
        "the cache is stale"
    );
    let fresh = verify_font_db(Some(&system.cache()), &loaded.db, || system.scan())
        .expect("the new font is news");
    assert!(has_family(&fresh, "BtvTest Wide"));
    // The cache was brought up to date, so the start after knows it without a scan.
    let next = load_font_db(Some(&system.cache()), &[], no_scan);
    assert!(has_family(&next.db, "BtvTest Wide"));
}

#[test]
fn a_font_removed_since_the_cache_was_saved_is_dropped_by_verification() {
    let system = System::with(&["BtvTestMono.ttf", "BtvTestSecond.ttf"]);
    load_font_db(Some(&system.cache()), &[], || system.scan());
    system.uninstall("BtvTestSecond.ttf");

    let loaded = load_font_db(Some(&system.cache()), &[], no_scan);
    let fresh = verify_font_db(Some(&system.cache()), &loaded.db, || system.scan())
        .expect("the removal is news");
    assert!(!has_family(&fresh, "BtvTest Second"));
    assert!(has_family(&fresh, "BtvTest Mono"));
    let next = load_font_db(Some(&system.cache()), &[], no_scan);
    assert!(!has_family(&next.db, "BtvTest Second"));
}

#[test]
fn a_configured_font_the_cache_does_not_know_is_scanned_for_at_once() {
    // Rather than start on a cache that would call the font not installed.
    let system = System::with(&["BtvTestMono.ttf"]);
    load_font_db(Some(&system.cache()), &[], || system.scan());
    system.install("BtvTestWide.ttf");

    let scans = Cell::new(0);
    let loaded = load_font_db(Some(&system.cache()), &["btvtest wide".to_string()], || {
        scans.set(scans.get() + 1);
        system.scan()
    });
    assert_eq!(scans.get(), 1);
    assert!(!loaded.provisional);
    assert!(has_family(&loaded.db, "BtvTest Wide"));
    // Fonts the cache does know never cost a scan.
    let loaded = load_font_db(
        Some(&system.cache()),
        &["BtvTest Mono".to_string(), "btvtest wide".to_string()],
        no_scan,
    );
    assert!(has_family(&loaded.db, "BtvTest Wide"));
}

#[test]
fn a_configured_font_that_is_not_installed_costs_one_scan_not_one_per_start() {
    let system = System::with(&["BtvTestMono.ttf"]);
    load_font_db(Some(&system.cache()), &[], || system.scan());
    let required = ["No Such Font".to_string()];

    let scans = Cell::new(0);
    load_font_db(Some(&system.cache()), &required, || {
        scans.set(scans.get() + 1);
        system.scan()
    });
    assert_eq!(scans.get(), 1, "the cache can't say it isn't installed");
    // Now it can: the scan that didn't find it is remembered.
    let loaded = load_font_db(Some(&system.cache()), &required, no_scan);
    assert!(loaded.provisional);
    // Until it's installed: then verification finds it, like any new font.
    system.install("BtvTestSecond.ttf");
    let fresh = verify_font_db(Some(&system.cache()), &loaded.db, || system.scan());
    assert!(fresh.is_some_and(|db| has_family(&db, "BtvTest Second")));
}

#[test]
fn a_damaged_cache_is_scanned_over() {
    let system = System::with(&["BtvTestMono.ttf"]);
    std::fs::write(system.cache(), b"\x93not a font cache").unwrap();
    let scans = Cell::new(0);
    let loaded = load_font_db(Some(&system.cache()), &[], || {
        scans.set(scans.get() + 1);
        system.scan()
    });
    assert_eq!(scans.get(), 1);
    assert!(has_family(&loaded.db, "BtvTest Mono"));
    // And replaced with a good one.
    let loaded = load_font_db(Some(&system.cache()), &[], no_scan);
    assert!(has_family(&loaded.db, "BtvTest Mono"));
}

#[test]
fn with_nowhere_to_cache_every_start_scans() {
    let system = System::with(&["BtvTestMono.ttf"]);
    for _ in 0..2 {
        let scans = Cell::new(0);
        let loaded = load_font_db(None, &[], || {
            scans.set(scans.get() + 1);
            system.scan()
        });
        assert_eq!(scans.get(), 1);
        assert!(!loaded.provisional);
    }
}
