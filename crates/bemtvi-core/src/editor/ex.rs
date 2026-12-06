//! Ex-command dispatch (`execute_ex`), range/address parsing, `:substitute`, and
//! the file/window/tab ex-commands.

use super::sandbox::subst_expr_src;
use super::*;
use crate::buffer::Buffer;
use crate::extmark::{VirtChunk, VirtDecor, VirtTextPos, DEFAULT_PRIORITY, SUBST_PREVIEW_NS};
use crate::highlight::HlDef;
use crate::input::{Key, KeyCode};
use crate::sandbox::SandboxError;
use crate::search::{Repl, SearchRegex};
use std::path::PathBuf;

/// Byte offset of the char boundary just past `byte` in `line`, or `line.len()`
/// at the end. Used to force the confirm walk past a zero-width match.
fn next_char_boundary(line: &str, byte: usize) -> usize {
    line[byte..]
        .chars()
        .next()
        .map_or(line.len(), |c| byte + c.len_utf8())
}

/// Which `:echo`-family command is running — they differ only in where the
/// evaluated text lands.
#[derive(Clone, Copy)]
enum EchoKind {
    /// `:echo` — message line only, *not* recorded in `:messages`.
    Transient,
    /// `:echomsg` — message line *and* the `:messages` history.
    Message,
    /// `:echoerr` — surfaced as an error (and recorded), like a failed command.
    Error,
}

/// A resolved, 0-based, inclusive line range parsed from the head of an
/// ex-command. `explicit` is false when no address was present and the range
/// defaulted to the current line (so a bare range can be told from none).
#[derive(Clone, Copy)]
struct ExRange {
    lo: usize,
    hi: usize,
    explicit: bool,
}

/// An in-flight `:s///c` confirm substitute (see [`Editor::subst_confirm`]). The
/// match-by-match walk over `[.., hi]`, paused on each match's `replace with …?`
/// prompt; the answer key ([`Editor::subst_confirm_key`]) drives it forward.
///
/// Positions track *live* (post-edit) rope coordinates: a `\r`-splitting
/// replacement pushes later lines down, so applying a match bumps `hi` and the
/// continuation line by the number of newlines it introduced. `cur` is the match
/// currently being prompted (`Some` while a prompt is showing).
pub(crate) struct SubstConfirm {
    re: SearchRegex,
    rep: String,
    /// Replace every match on a line (`g`), not just the first.
    global: bool,
    /// Last line to scan, in live coordinates (grows as `\r` splits add lines).
    hi: usize,
    /// Line currently being scanned, in live coordinates.
    line: usize,
    /// Next byte offset to search from within `line`.
    byte: usize,
    /// The match awaiting an answer: `(start, end, expanded replacement)`.
    cur: Option<(usize, usize, String)>,
    /// `y`/`a`/`l` to one match already happened on the current line.
    line_dirty: bool,
    /// Where the previous *non-empty* match on `line` ended: an empty match right
    /// there is not a new match (the regex engine's and vim's rule), so the walk
    /// steps over it instead of prompting.
    no_empty_at: Option<usize>,
    subs: usize,
    nlines: usize,
    last_changed: Option<usize>,
    /// The single undo snapshot is pushed lazily, on the first applied match.
    pushed: bool,
}

/// `:global`'s marked target lines, followed across every edit its commands make
/// (vim's mark-then-execute): each target is a `(row, 0)` position shifted by the
/// buffer's own mark rule ([`crate::buffer::shift_point`]), and dropped when an
/// edit deletes its line. Rows are stored relative to a shared `base`, so the
/// common edit — one at or before every remaining target — shifts them all in
/// O(1) instead of rewriting the list per command.
struct GlobalTargets {
    rows: Vec<i64>,
    base: i64,
    alive: Vec<bool>,
}

impl GlobalTargets {
    fn new(lines: Vec<usize>) -> Self {
        let alive = vec![true; lines.len()];
        GlobalTargets {
            rows: lines.into_iter().map(|l| l as i64).collect(),
            base: 0,
            alive,
        }
    }

    fn len(&self) -> usize {
        self.rows.len()
    }

    /// Target `i`'s current line, or `None` once its line was deleted.
    fn row(&self, i: usize) -> Option<usize> {
        self.alive[i].then(|| (self.rows[i] + self.base).max(0) as usize)
    }

    /// Shift targets `next..` (sorted by row) across one edit that replaced
    /// `[s, oe)` with text ending at `ne`.
    fn shift(&mut self, next: usize, s: (usize, usize), oe: (usize, usize), ne: (usize, usize)) {
        let base = self.base;
        let pos = |r: i64| ((r + base).max(0) as usize, 0usize);
        let tail = &self.rows[next..];
        let lo = next + tail.partition_point(|&r| pos(r) < s);
        let mid = next + tail.partition_point(|&r| pos(r) < oe);
        // Inside the replaced span: a swallowed line is gone; otherwise the target
        // collapses onto the edit's start, as a mark does.
        for i in lo..mid {
            if oe.0 > pos(self.rows[i]).0 {
                self.alive[i] = false;
            }
            self.rows[i] = s.0 as i64 - base;
        }
        let delta = ne.0 as i64 - oe.0 as i64;
        if delta != 0 {
            if mid == next {
                self.base += delta;
            } else {
                for r in &mut self.rows[mid..] {
                    *r += delta;
                }
            }
        }
    }
}

/// Split a substitute body (everything after the leading delimiter) into
/// `(pattern, replacement, flags)` on unescaped `delim`. A `\` before the
/// delimiter makes it literal (dropped from the field); any other `\x` is kept
/// verbatim so the regex / replacement expander sees it. Everything past the
/// second delimiter — the flags and trailing count — is taken verbatim.
/// Expand an unescaped `~` in a substitute replacement to `prev` (the previous
/// replacement string); `\~` stays a literal tilde. All other backslash escapes
/// pass through verbatim for [`SearchRegex::substitute_line`]'s expansion pass to
/// handle. Errors (`Err(())`) on a bare `~` when there is no previous
/// replacement, so the caller can fail loud rather than insert nothing.
fn expand_tilde(rep: &str, prev: Option<&str>) -> Result<String, ()> {
    let mut out = String::new();
    let mut chars = rep.chars();
    while let Some(c) = chars.next() {
        match c {
            // Copy a backslash escape (e.g. `\~`, `\r`) through untouched.
            '\\' => {
                out.push('\\');
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '~' => match prev {
                Some(p) => out.push_str(p),
                None => return Err(()),
            },
            _ => out.push(c),
        }
    }
    Ok(out)
}

/// Expand a leading `~` / `~/…` in a file argument to the home directory (vim
/// filename expansion). Only the argument's leading tilde is special; `~` anywhere
/// else is a literal path character. `~user` (a passwd lookup, which the core has no
/// way to resolve) and a `~` with no resolvable home are left verbatim. Borrows when
/// there is nothing to expand.
///
/// `home_override` is the **daemon's** home in a remote session (seeded at connect):
/// the core runs on the client but the read lands on the daemon, so `~` must mean the
/// daemon's home there. `None` — the local case — resolves this process's home via
/// [`crate::stdpath::home_dir`].
fn expand_leading_tilde<'a>(
    arg: &'a str,
    home_override: Option<&std::path::Path>,
) -> std::borrow::Cow<'a, str> {
    let Some(rest) = arg.strip_prefix('~') else {
        return std::borrow::Cow::Borrowed(arg);
    };
    // `~` alone or `~/…`; `~user` (a non-empty, non-`/` remainder) is not ours.
    if !(rest.is_empty() || rest.starts_with('/')) {
        return std::borrow::Cow::Borrowed(arg);
    }
    let home = match home_override {
        Some(h) => Some(h.to_string_lossy().into_owned()),
        None => crate::stdpath::home_dir().map(|h| h.to_string_lossy().into_owned()),
    };
    match home {
        Some(home) => std::borrow::Cow::Owned(format!("{home}{rest}")),
        None => std::borrow::Cow::Borrowed(arg),
    }
}

/// Whether `body` (a substitute body, everything after the opening delimiter)
/// contains an **unescaped** `delim` — i.e. the replacement half has been opened
/// (`:s/pat/…`). A `\delim` is a literal delimiter and doesn't count; any other
/// `\x` skips its escaped char. Used to hand the match off from the plain pattern
/// preview to the richer replacement diff preview.
fn has_unescaped_delim(body: &str, delim: char) -> bool {
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next(); // skip the escaped char (incl. an escaped delimiter)
        } else if c == delim {
            return true;
        }
    }
    false
}

fn split_substitute(body: &str, delim: char) -> (String, String, String) {
    let mut parts: Vec<String> = vec![String::new()];
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        // Once pat and rep are captured, flags + count are taken verbatim.
        if parts.len() >= 3 {
            parts[2].push(c);
        } else if c == '\\' {
            let cur = parts.last_mut().expect("at least one part");
            match chars.next() {
                Some(n) if n == delim => cur.push(delim),
                Some(n) => {
                    cur.push('\\');
                    cur.push(n);
                }
                None => cur.push('\\'),
            }
        } else if c == delim {
            parts.push(String::new());
        } else {
            parts.last_mut().expect("at least one part").push(c);
        }
    }
    let pat = parts.first().cloned().unwrap_or_default();
    let rep = parts.get(1).cloned().unwrap_or_default();
    let flags = parts.get(2).cloned().unwrap_or_default();
    (pat, rep, flags)
}

/// Split a `:global` body (everything after the leading delimiter) into
/// `(pattern, command)` on the first unescaped `delim`. `\delim` is a literal
/// delimiter in the pattern; everything past the delimiter is the command, taken
/// verbatim (it may itself contain delimiters). No closing delimiter → an empty
/// command (the caller defaults it to `:print`).
fn split_global(body: &str, delim: char) -> (String, String) {
    let mut pat = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(n) if n == delim => pat.push(delim),
                Some(n) => {
                    pat.push('\\');
                    pat.push(n);
                }
                None => pat.push('\\'),
            },
            _ if c == delim => return (pat, chars.collect()),
            _ => pat.push(c),
        }
    }
    (pat, String::new())
}

/// Recognize `:norm[al][!]` at the start of an ex remainder, returning
/// `(bang, literal_arg)` — or `None` when it isn't the `:normal` command. The
/// name accepts vim's abbreviations (`norm`..`normal`); without a `!` the name
/// must be followed by a space or end of line, so `:normalize` / `:normx` stay
/// other commands. One separating space after the name (and optional bang) is
/// consumed; everything after it is the literal argument, untrimmed.
fn parse_normal_prefix(rest: &str) -> Option<(bool, &str)> {
    // Longest first, so the full name is consumed before a shorter abbreviation.
    let after_name = ["normal", "norma", "norm"]
        .into_iter()
        .find_map(|n| rest.strip_prefix(n))?;
    let (bang, after_bang) = match after_name.strip_prefix('!') {
        Some(b) => (true, b),
        None => (false, after_name),
    };
    if !bang {
        // The bang already separates the name from its argument; without it the
        // name must end here or at a space (else it's a longer command name).
        match after_bang.chars().next() {
            None | Some(' ') => {}
            Some(_) => return None,
        }
    }
    Some((bang, after_bang.strip_prefix(' ').unwrap_or(after_bang)))
}

/// Convert a `:normal` literal argument into keys — one keystroke per character.
/// Control bytes map to their named keys (`\r`/`\n`→Enter, `\x1b`→Esc, `\t`→Tab,
/// `\x08`/`\x7f`→Backspace) or, for the rest of the C0 range, `<C-letter>`
/// (`\x17`→`<C-w>`), matching vim's handling of a control byte embedded via
/// `:execute "normal! …"`. Every other character is itself.
fn normal_keys(arg: &str) -> Vec<Key> {
    arg.chars()
        .map(|c| match c {
            '\r' | '\n' => Key::new(KeyCode::Enter),
            '\x1b' => Key::new(KeyCode::Esc),
            '\t' => Key::new(KeyCode::Tab),
            '\x08' | '\x7f' => Key::new(KeyCode::Backspace),
            c if ('\u{1}'..='\u{1a}').contains(&c) => Key::ctrl((b'a' + (c as u8 - 1)) as char),
            c => Key::char(c),
        })
        .collect()
}

/// The directory part of `f` (vim's `:h` modifier): everything up to the last
/// `/`. No slash → `.` (the current directory); a single leading `/` → `/`.
fn fmod_head(f: &str) -> String {
    match f.rfind('/') {
        None => ".".to_string(),
        Some(0) => "/".to_string(),
        Some(p) => f[..p].to_string(),
    }
}

/// The last path component of `f` (vim's `:t` modifier).
fn fmod_tail(f: &str) -> String {
    match f.rfind('/') {
        Some(p) => f[p + 1..].to_string(),
        None => f.to_string(),
    }
}

/// `f` with the last extension of its tail component stripped (vim's `:r`
/// modifier). A leading dot is *not* an extension (`.bashrc:r` == `.bashrc`).
fn fmod_root(f: &str) -> String {
    let (dir, tail) = match f.rfind('/') {
        Some(p) => (&f[..=p], &f[p + 1..]),
        None => ("", f),
    };
    let cut = tail
        .char_indices()
        .rev()
        .find(|&(idx, c)| c == '.' && idx >= 1)
        .map(|(idx, _)| idx);
    match cut {
        Some(idx) => format!("{dir}{}", &tail[..idx]),
        None => f.to_string(),
    }
}

/// The extension of `f` (vim's `:e` modifier), or `""` when the tail has none. A
/// run of `k` consecutive `:e` widens it to the last `k` dot-separated components
/// (capped at the count present) — vim's quirk, mirrored from `vim.fn.fnamemodify`.
fn fmod_ext(f: &str, k: usize) -> String {
    let tail = fmod_tail(f);
    let dots: Vec<usize> = tail
        .char_indices()
        .filter(|&(idx, c)| c == '.' && idx >= 1)
        .map(|(idx, _)| idx)
        .collect();
    if dots.is_empty() {
        return String::new();
    }
    let idx = dots.len().saturating_sub(k);
    tail[dots[idx] + 1..].to_string()
}

/// Apply a validated run of filename modifiers (`h`/`t`/`r`/`e` letters, the `:`
/// already stripped) to `fname`, left to right. Consecutive `e`s collapse into a
/// single widened [`fmod_ext`] call.
fn apply_file_mods(fname: &str, mods: &[char]) -> String {
    let mut fname = fname.to_string();
    let mut i = 0;
    while i < mods.len() {
        match mods[i] {
            'h' => {
                fname = fmod_head(&fname);
                i += 1;
            }
            't' => {
                fname = fmod_tail(&fname);
                i += 1;
            }
            'r' => {
                fname = fmod_root(&fname);
                i += 1;
            }
            'e' => {
                let mut k = 0;
                while i < mods.len() && mods[i] == 'e' {
                    k += 1;
                    i += 1;
                }
                fname = fmod_ext(&fname, k);
            }
            // Only the four pure modifiers reach here; the parser rejects the rest.
            _ => i += 1,
        }
    }
    fname
}

/// Parse the leading `++opt` read options of an `:edit` argument, returning
/// `(forced_encoding, rest)` where `rest` is the remaining file argument (trimmed).
///
/// The only option supported is `++enc=<encoding>` / `++encoding=<encoding>` — vim's
/// forced-encoding read option, which decodes the file with `<encoding>` instead of
/// running `'fileencodings'` detection. `<encoding>` is validated against the same
/// label set `:set fileencoding=` accepts ([`crate::encoding::Encoding::from_label`], so
/// the `replacement` codec and the `ucs-bom` detection pseudo-entry are rejected too); an
/// unknown option name or encoding is a loud `E474`. As in vim the options must precede
/// the filename (`:e ++enc=shift_jis file`), so parsing stops at the first non-`++` token.
fn parse_edit_plusplus(args: &str) -> Result<(Option<String>, String), String> {
    let mut enc: Option<String> = None;
    let mut rest = args.trim_start();
    while let Some(after) = rest.strip_prefix("++") {
        let (tok, tail) = match after.find(char::is_whitespace) {
            Some(i) => (&after[..i], after[i..].trim_start()),
            None => (after, ""),
        };
        let (key, val) = tok
            .split_once('=')
            .ok_or_else(|| format!("E474: Invalid argument: ++{tok}"))?;
        match key {
            "enc" | "encoding" => {
                if crate::encoding::Encoding::from_label(val).is_none() {
                    return Err(format!("E474: Invalid argument: ++enc={val}"));
                }
                enc = Some(val.to_string());
            }
            _ => return Err(format!("E474: Invalid argument: ++{tok}")),
        }
        rest = tail;
    }
    Ok((enc, rest.trim().to_string()))
}

/// Trim an ex-command argument string: drop all leading ASCII whitespace, and
/// drop trailing ASCII whitespace *unless the last whitespace char is escaped by
/// an odd number of preceding backslashes* (a `\ `-protected trailing space, which
/// vim keeps for the arg parser to unescape — e.g. `:set fillchars=eob:\ `). For an
/// argument with no escaped trailing space this is exactly `str::trim`.
fn trim_ex_args(s: &str) -> &str {
    let s = s.trim_start();
    let trimmed = s.trim_end();
    // `trim_end` may have eaten a backslash-escaped space; give back the single
    // whitespace char if the backslash run just before it is odd (so the last
    // backslash escapes the space rather than being a literal `\\`).
    if trimmed.len() < s.len() {
        let backslashes = trimmed.bytes().rev().take_while(|&b| b == b'\\').count();
        if backslashes % 2 == 1 {
            // Keep one trailing whitespace char (the escaped one) — a whole char,
            // which `trim_end` counts in Unicode and may span several bytes.
            let ws = s[trimmed.len()..].chars().next().map_or(1, char::len_utf8);
            return &s[..trimmed.len() + ws];
        }
    }
    trimmed
}

/// Split an ex-command into `(name, bang, args)`.
fn split_ex(cmd: &str) -> (&str, bool, &str) {
    let bytes = cmd.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    let name = &cmd[..i];
    let mut bang = false;
    if i < bytes.len() && bytes[i] == b'!' {
        bang = true;
        i += 1;
    }
    // Leading whitespace is always insignificant; trailing whitespace is dropped
    // too, *except* a final whitespace run that is backslash-escaped (`:set
    // fillchars=eob:\ `, `:w file\ name`) — vim keeps that, and the per-command
    // arg parsers unescape it. Stripping it here would leave a dangling backslash.
    let args = trim_ex_args(&cmd[i..]);
    (name, bang, args)
}

/// Commands that see a `|` as **part of their argument** rather than as a command
/// separator — vim's `:help :bar` exception list, restricted to the commands bemtvi
/// has. Their argument is itself code or a shell/keystroke string, so a bar inside
/// it belongs to *them*: `:g/x/s/a/b/|d` is one `:global` whose sub-command chains,
/// and `:normal A|` types a literal bar.
///
/// Spelled as `(full name, minimal abbreviation length)` prefix rules — the same
/// abbreviation model the dispatchers use — rather than a flat spelling list, so
/// this can't drift out of sync with the spellings the dispatch arms accept (it
/// once listed only `g`/`global` while the dispatcher took `gl`/`glo`/…, so
/// `:glo/pat/cmd|tail` mis-split at the bar and ran `tail` as its own command).
/// The not-yet-implemented vim-parity names (`function`, the `*do` family) keep
/// `min == len` (exact spelling only), preserving their previous behavior.
fn ex_takes_bar(name: &str) -> bool {
    const TAKES_BAR: &[(&str, usize)] = &[
        ("normal", 4),   // norm..normal (parse_normal_prefix)
        ("global", 1),   // g..global
        ("vglobal", 1),  // v..vglobal
        ("autocmd", 2),  // au..autocmd (server excmd)
        ("command", 3),  // com..command (server excmd)
        ("make", 3),     // mak|make (server excmd)
        ("help", 1),     // h..help (server excmd)
        ("lua", 3),      // exact
        ("function", 4), // func..function; not dispatched yet
        ("luado", 5),
        ("argdo", 5),
        ("bufdo", 5),
        ("windo", 5),
        ("tabdo", 5),
        ("cdo", 3),
        ("ldo", 3),
    ];
    TAKES_BAR
        .iter()
        .any(|&(full, min)| ex_name_matches(name, full, min))
}

/// Whether `name` spells the command `full` at one of its accepted abbreviation
/// lengths — a prefix of `full` at least `min` bytes long, the dispatchers'
/// abbreviation model (same hazard class as [`ex_takes_bar`]'s table: a flat
/// spelling list re-typed per site drifts).
fn ex_name_matches(name: &str, full: &str, min: usize) -> bool {
    name.len() >= min && full.starts_with(name)
}

/// Whether `name` spells `:s[ubstitute]` at any accepted abbreviation. The ONE
/// substitute-name check every recognizing site shares — dispatch, the bar
/// splitter's section count ([`ex_pattern_sections`]), and the three `:s` preview
/// paths — so a spelling can't land in one and drift from the others.
fn is_substitute_name(name: &str) -> bool {
    ex_name_matches(name, "substitute", 1)
}

/// The argument's opening pattern delimiter, if its first char can open one — any
/// non-alphanumeric char except `\` and `"`, exactly as `:s` / `:g` read it.
fn subst_delim(args: &str) -> Option<char> {
    args.chars()
        .next()
        .filter(|&d| !d.is_alphanumeric() && d != '\\' && d != '"')
}

/// The substitute argument's delimiter and body once its **replacement half has
/// opened** — an opening delimiter with a second unescaped one typed after it
/// (`:s/pat/…`). The gate the diff-preview paths share ([`Editor::subst_preview`]
/// and its structural twin [`Editor::subst_preview_active`]).
fn open_subst_body(args: &str) -> Option<(char, &str)> {
    let delim = subst_delim(args)?;
    let body = &args[delim.len_utf8()..];
    has_unescaped_delim(body, delim).then_some((delim, body))
}

/// Byte index where the command *name* starts — past a leading `:`, whitespace, and
/// any address range. Search addresses (`/pat/`, `?pat?`) are skipped as spans so a
/// bar inside a pattern can't be mistaken for the command name's start.
fn ex_name_start(cmd: &str) -> usize {
    let bytes = cmd.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b':' | b'.' | b'$' | b'%' | b',' | b';' | b'+' | b'-' => i += 1,
            b'0'..=b'9' => i += 1,
            // `'a` — a mark address; the mark char is never a delimiter.
            b'\'' => i += 2,
            // A `/pat/` or `?pat?` address: skip to the closing (unescaped) delimiter.
            d @ (b'/' | b'?') => {
                i += 1;
                while i < bytes.len() && bytes[i] != d {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            _ => break,
        }
    }
    i.min(cmd.len())
}

/// How many leading **delimited** sections a command's argument opens — sections a
/// bar can legally appear inside, so [`split_ex_bar`] must scan past them.
/// `:s/pat/rep/flags` has two, `:vimgrep /pat/flags files…` has one, everything else
/// has none.
fn ex_pattern_sections(name: &str) -> usize {
    if is_substitute_name(name) {
        2
    } else if ex_name_matches(name, "vimgrepadd", 3) || ex_name_matches(name, "lvimgrepadd", 4) {
        // vim..vimgrep and vimgrepa..vimgrepadd are all ≥3-byte prefixes of
        // `vimgrepadd` (likewise the `l` forms of `lvimgrepadd`), and both commands
        // open the same single `/pat/` section.
        1
    } else {
        0
    }
}

/// Byte index just past a command's leading delimited sections, given the index
/// where its argument starts and how many sections it opens
/// ([`ex_pattern_sections`]). Bars before this point belong to the pattern
/// ([`split_ex_bar`]); flags, file arguments, and any `|` separator follow it.
///
/// The delimiter is whatever non-alphanumeric char opens the argument (`:s!a!b!` is
/// as valid as `:s/a/b/`), and `\` escapes it. An argument that opens no section — a
/// bare `:s`, or an alphanumeric flag/count — has none, so the scan starts right at
/// the argument. An unterminated section runs to the end of the line, exactly as
/// [`split_substitute`] reads it.
///
/// Skipping the whole span (rather than reasoning about escapes inside it) is what
/// keeps this correct under either `'regexsyntax'` engine: PCRE alternates on a bare
/// `|`, vim's on `\|`, and neither one's bars reach the separator scan.
fn pattern_sections_end(cmd: &str, arg_start: usize, sections: usize) -> usize {
    let bytes = cmd.as_bytes();
    let mut i = arg_start;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let Some(&delim) = bytes.get(i) else {
        return i;
    };
    if delim.is_ascii_alphanumeric() || delim == b'\\' || delim == b'"' || delim == b'|' {
        return i;
    }
    i += 1;
    // Each section ends at the next unescaped delimiter.
    for _ in 0..sections {
        while i < bytes.len() && bytes[i] != delim {
            i += if bytes[i] == b'\\' { 2 } else { 1 };
        }
        if i >= bytes.len() {
            return bytes.len();
        }
        i += 1;
    }
    i.min(bytes.len())
}

/// Split a command line at the first `|` that separates two commands, into
/// `(first command, rest of the line)`. `None` when the whole line is one command.
///
/// A bar is a separator unless it is backslash-escaped, the line's command takes the
/// bar as part of its argument ([`ex_takes_bar`]), or it sits inside a leading
/// delimited pattern section ([`ex_pattern_sections`]).
///
/// That last case is where bemtvi departs from vim, and it matters: bemtvi's regex
/// flavor is PCRE, so a **bare** `|` is alternation (`:s/two|three/X/`) and `\|` is a
/// literal bar — the reverse of vim, where `\|` alternates and a bare bar always
/// separates commands. Splitting on the bare bar would silently truncate the pattern
/// and run its tail as a command, so the scan skips past the delimited sections and
/// only looks for a separator after the final delimiter (`:s/a/b/|w` still chains).
fn split_ex_bar(cmd: &str) -> Option<(&str, &str)> {
    let bytes = cmd.as_bytes();
    let mut i = ex_name_start(cmd);
    // The command name, for the takes-a-bar check. `:!cmd` (filter through a shell)
    // has no alphabetic name and takes the rest of the line verbatim.
    if bytes.get(i) == Some(&b'!') {
        return None;
    }
    // `:={expr}` evaluates a Lua expression, so a `|` inside it is the operand it is
    // in Lua (5.4 bitwise-or), not a command separator — the whole rest is the expr,
    // exactly as `:lua` swallows its chunk.
    if bytes.get(i) == Some(&b'=') {
        return None;
    }
    let name_end = i + cmd[i..]
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    if ex_takes_bar(&cmd[i..name_end]) {
        return None;
    }
    let sections = ex_pattern_sections(&cmd[i..name_end]);
    if sections > 0 {
        i = pattern_sections_end(cmd, name_end, sections);
    }
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'|' => return Some((&cmd[..i], &cmd[i + 1..])),
            _ => i += 1,
        }
    }
    None
}

/// Parse a buffer-navigation count argument (`:bnext 2`). Empty / invalid / zero
/// all mean 1, matching vim's default repeat count.
/// The count of a quickfix / location-list stepping command: its argument
/// (`:cnext 2`), else a bare number in front of it (`:2cnext`), which vim reads as a
/// count, not a line — so it isn't clamped to the buffer the way a range is.
fn qf_count(args: &str, range_text: &str) -> Option<usize> {
    parse_opt_count_arg(args).or_else(|| {
        let lead = range_text.trim();
        (!lead.is_empty() && lead.bytes().all(|b| b.is_ascii_digit()))
            .then(|| lead.parse::<usize>().ok())
            .flatten()
            .filter(|n| *n > 0)
    })
}

fn parse_count_arg(args: &str) -> usize {
    parse_opt_count_arg(args).unwrap_or(1)
}

/// Format vim's substitute summary line — `"{count} {sing|plur} on {lines}
/// line[s]"` — with the count/line singular-plural agreement the `:s` counting,
/// edit, and confirm passes all share (only the noun differs: `match`/`matches`
/// for the `n` flag, `substitution`/`substitutions` for an actual run).
fn fmt_subst_report(count: usize, sing: &str, plur: &str, lines: usize) -> String {
    format!(
        "{count} {} on {lines} {}",
        if count == 1 { sing } else { plur },
        if lines == 1 { "line" } else { "lines" },
    )
}

/// A positive numeric command argument, or `None` when absent / non-numeric. The
/// `Option`-preserving form of [`parse_count_arg`] — `:tabnext` (no count → next
/// tab) needs the absent case distinguished from `1` (no count → tab 1).
fn parse_opt_count_arg(args: &str) -> Option<usize> {
    args.trim().parse::<usize>().ok().filter(|n| *n > 0)
}

/// Parse a `:sleep` argument: `{n}` = seconds, `{n}m` = milliseconds, empty =
/// 1 second (matching vim). Returns a vim-style `E475` error string for
/// non-integer input.
fn parse_sleep(args: &str) -> Result<u64, String> {
    let a = args.trim();
    if a.is_empty() {
        return Ok(1000);
    }
    let invalid = || format!("E475: Invalid argument: {a}");
    match a.strip_suffix('m') {
        Some(ms) => ms.trim().parse::<u64>().map_err(|_| invalid()),
        None => a
            .parse::<u64>()
            .map(|secs| secs.saturating_mul(1000))
            .map_err(|_| invalid()),
    }
}

impl Editor {
    /// The current buffer's file name as typed (vim's `%`), or `None` when the
    /// buffer is unnamed.
    fn current_file_name(&self) -> Option<String> {
        self.buffer()
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .filter(|s| !s.is_empty())
    }

    /// The alternate buffer's file name (vim's `#`), or `None` when there is no
    /// alternate or it is unnamed.
    ///
    /// Reads the tracked *name* rather than the alternate buffer's live path: `#` is
    /// a file name in vim and outlives the buffer it named, so `:e #` still reloads a
    /// file whose buffer has been `:bdelete`d (the `:%bd|e#` idiom).
    pub fn alternate_file_name(&self) -> Option<String> {
        self.alternate_name
            .as_ref()
            .map(|p| p.display().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Expand the `%` (current file) and `#` (alternate file) tokens in a file
    /// argument, each optionally followed by a run of `:` filename modifiers
    /// (`:h` head, `:t` tail, `:r` root, `:e` extension). `\%` / `\#` are literal.
    /// A `:` not introducing a known modifier ends the run and stays literal.
    ///
    /// A leading `~` / `~/…` first expands to `$HOME` (vim filename expansion): only
    /// the argument's leading tilde is special (`~` elsewhere is literal), and `~user`
    /// — a passwd lookup — is left verbatim. Reading `$HOME` from the env here matches
    /// [`absolutize_normalize`](super::absolutize_normalize) reading the process cwd:
    /// the core resolves paths against the process it runs in (the daemon's, for a
    /// remote session), which is where the file read lands.
    ///
    /// Returns the rewritten argument, or a vim-style error string when a token
    /// has no name to substitute, or when an env-dependent *modifier* (`:p` / `:~` /
    /// `:.`) is used — those need the working directory, which the pure core
    /// deliberately can't reconstruct, so they fail loud rather than mis-expand.
    pub(crate) fn expand_file_arg(&self, arg: &str) -> Result<String, String> {
        let expanded = expand_leading_tilde(arg, self.remote_home.as_deref());
        let chars: Vec<char> = expanded.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            // `\%` / `\#` insert a literal `%` / `#`; off Windows (where `\` is the
            // separator) so does a backslash before any other char `fnameescape`
            // escapes, so an escaped name opens the file it names.
            if c == '\\'
                && chars
                    .get(i + 1)
                    .is_some_and(|&n| crate::ex_names::is_fname_escaped(n))
            {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c != '%' && c != '#' {
                out.push(c);
                i += 1;
                continue;
            }
            // `#{N}` is buffer N's file name (vim's `:e #2`); a bare `#` the alternate.
            let digits: String = chars[i + 1..]
                .iter()
                .take_while(|d| d.is_ascii_digit())
                .collect();
            let name = if c == '%' {
                self.current_file_name()
                    .ok_or_else(|| "E499: Empty file name for '%'".to_string())?
            } else if !digits.is_empty() {
                let n: u64 = digits.parse().unwrap_or(0);
                i += digits.len();
                self.buffers
                    .map
                    .get(&BufferId(n))
                    .and_then(|b| b.buffer.path.as_ref())
                    .map(|p| p.display().to_string())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        format!("E194: No alternate file name to substitute for '#{n}'")
                    })?
            } else {
                self.alternate_file_name().ok_or_else(|| {
                    "E194: No alternate file name to substitute for '#'".to_string()
                })?
            };
            i += 1;
            // Consume a run of `:x` modifiers immediately following the token.
            let mut mods = Vec::new();
            while chars.get(i) == Some(&':') {
                match chars.get(i + 1) {
                    Some(&m @ ('h' | 't' | 'r' | 'e')) => {
                        mods.push(m);
                        i += 2;
                    }
                    Some(&m @ ('p' | '~' | '.')) => {
                        return Err(format!(
                            "E499: ':{m}' filename modifier is not supported in \
                             command-line expansion (needs the working directory)"
                        ));
                    }
                    // A `:` that isn't a modifier ends the run; it stays literal.
                    _ => break,
                }
            }
            out.push_str(&apply_file_mods(&name, &mods));
        }
        Ok(out)
    }

    /// Expand `%`/`#` in a file argument for dispatch, echoing and returning `None`
    /// on a bad expansion so the caller aborts the command (vim's behavior).
    pub fn expand_file_arg_or_echo(&mut self, arg: &str) -> Option<String> {
        match self.expand_file_arg(arg) {
            Ok(s) => Some(s),
            Err(e) => {
                self.echo(e);
                None
            }
        }
    }

    /// Run one command line, which may chain several commands with `|` (vim's
    /// `:bar`) — `:%bd|e#|bd#`, `:w|q`, `:e file|normal G`.
    ///
    /// Splitting is escape- and command-aware: `\|` is a literal bar (so `:s/a\|b/c/`
    /// keeps its alternation), and a command that takes the bar as *part of its
    /// argument* ([`ex_takes_bar`]) swallows the rest of the line. As in vim, a
    /// segment that reports an error aborts the rest of the chain — `:e missing|%d`
    /// must not delete the buffer it failed to replace.
    pub(crate) fn execute_ex(&mut self, raw: &str) {
        if split_ex_bar(raw).is_none() {
            // The overwhelmingly common single-command case: no split, no state to
            // reset — run the line exactly as before.
            self.execute_ex_one(raw);
            return;
        }
        // Only a *fresh* error aborts the chain, so clear any stale flag left by an
        // earlier command line before watching it.
        self.message_error = false;
        let mut rest = raw;
        loop {
            let (seg, tail) = match split_ex_bar(rest) {
                Some((seg, tail)) => (seg, Some(tail)),
                None => (rest, None),
            };
            let deferred_before = self.deferred_commands.len();
            self.execute_ex_one(seg);
            // `:s/…/|4`: the next segment's move is not where this one's edit ended.
            self.note_edit_end();
            let Some(tail) = tail else { return };
            if self.message_error {
                return;
            }
            // This segment is unknown to the core and will run *after* the tick. The
            // rest of the line has to wait for it rather than running now — otherwise
            // `:MyCmd|w` writes before `MyCmd` has done anything. Hand the tail over
            // to the same queue, right behind it.
            if self.deferred_commands.len() > deferred_before {
                self.deferred_commands
                    .push(DeferredCmd::Chain(tail.to_string()));
                return;
            }
            rest = tail;
        }
    }

    fn execute_ex_one(&mut self, raw: &str) {
        // Escape-aware trim: a backslash-escaped trailing space (`:set
        // fillchars=eob:\ `) must survive to the per-command arg parser, so a plain
        // `raw.trim()` here (which would eat it, leaving a dangling `\`) is wrong.
        let cmd = trim_ex_args(raw);
        if cmd.is_empty() {
            return;
        }

        // `:normal`'s argument is *literal*, so whitespace at the end of it is a
        // real keystroke — `\t` is `<Tab>` (== `<C-i>`, jump forward) and a space
        // is `l` — but the trim above has just eaten it. When the line did lose a
        // trailing run, re-parse it from `raw` and dispatch `:normal` with the
        // argument untrimmed. Only leading whitespace is skipped, which is always
        // insignificant, and a range prefix (`%`, `2,3`) can't carry a meaningful
        // trailing space either, so nothing significant is lost by the pre-parse.
        // Guarded on the length change so the common no-trailing-space line keeps
        // the single range parse below.
        let lead = raw.trim_start();
        if lead.len() > cmd.len() {
            if let Ok((range, rest)) = self.parse_ex_range(lead) {
                if let Some((bang, body)) = parse_normal_prefix(rest.trim_start()) {
                    if !self.refuse_disabled("normal") {
                        self.ex_normal(range, bang, body);
                    }
                    return;
                }
            }
        }

        // Strip and resolve any leading range (`.`, `$`, `%`, `N`, `+N`, `lo,hi`)
        // before the command name. A range with no command moves the cursor to
        // the last address; a malformed range fails loud rather than guessing.
        let (range, rest) = match self.parse_ex_range(cmd) {
            Ok(parsed) => parsed,
            Err(e) => {
                self.echo(e);
                return;
            }
        };
        // The raw range text (`%`, `2,3`, …) preceding the command name. Line-range
        // commands use the resolved `range`; the buffer-range commands (`:bdelete`
        // & co.) re-parse this span as *buffer numbers* instead.
        let range_text = &cmd[..cmd.len() - rest.len()];
        let rest = rest.trim_start();
        if rest.is_empty() {
            if range.explicit {
                // A `:line` move is a jump: stash the previous-context mark first.
                self.record_jump_context();
                self.cursor.line = range.hi;
                self.cursor.col = self.first_non_blank(range.hi);
            }
            return;
        }

        // `:&` and `:&&` repeat the last substitute (a bare `&` resets its flags;
        // `&&` keeps them). These have no alphabetic name, so they're matched on
        // the raw remainder before `split_ex` would strip an empty name.
        if let Some(after) = rest.strip_prefix("&&") {
            if !self.refuse_disabled("&&") {
                self.repeat_substitute(range, after.trim(), true);
            }
            return;
        }
        if let Some(after) = rest.strip_prefix('&') {
            if !self.refuse_disabled("&") {
                self.repeat_substitute(range, after.trim(), false);
            }
            return;
        }

        // `:={expr}` — neovim's shorthand for `:lua vim.print({expr})`: evaluate the
        // Lua expression and pretty-print the result. Like `:&`, it has no alphabetic
        // name, so it's matched on the raw remainder ahead of `split_ex`. bemtvi's own
        // touch: it also pops the `:messages` panel so a multi-line value is fully
        // visible. (`:lua= {expr}` is the same shorthand with an explicit prefix,
        // handled in the `lua` arm below.)
        if let Some(expr) = rest.strip_prefix('=') {
            if !self.refuse_disabled("=") {
                self.print_lua_expr(expr);
            }
            return;
        }

        // `:[range]normal[!] {commands}` runs its argument as **literal**
        // keystrokes — `<CR>` is the four chars `<`,`C`,`R`,`>` (not Enter) and
        // whitespace is significant — so it is recognized here, ahead of
        // `split_ex`, which trims the argument and is blind to that literal shape.
        // `:execute "normal! …"` is how special keys are embedded, exactly as in
        // vim. An argument ending in whitespace has already been dispatched by the
        // pre-parse above; this arm handles the rest, where `rest` and the raw
        // remainder agree.
        if let Some((bang, body)) = parse_normal_prefix(rest) {
            if !self.refuse_disabled("normal") {
                self.ex_normal(range, bang, body);
            }
            return;
        }

        let (typed, bang, args) = split_ex(rest);
        // The command by its canonical name (`e` → `edit`): every arm below is spelled
        // that way, from the one spelling list (`crate::ex_names`). A user command's
        // name is its own.
        let name = crate::ex_names::canonical_or_self(typed);
        if self.refuse_disabled(typed) {
            return;
        }
        match name {
            "write" => {
                // `:w !{cmd}` pipes the buffer to a command and `:w >> {file}` appends;
                // neither is built, and taking the argument as a file name would save
                // to a file called `!cmd` or `>> file`.
                let a = args.trim_start();
                if a.starts_with('!') {
                    self.echo("E: :write !{cmd} (writing to a command) is not supported");
                } else if a.starts_with(">>") {
                    self.echo("E: :write >> {file} (appending) is not supported");
                } else if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_write_range(&a, bang, range);
                }
            }
            "quit" => self.ex_quit(bang),
            "wq" => {
                // Write the current buffer, then `:q` it (close the window, or
                // quit on the last window). A failed write leaves the buffer
                // modified, so a last-window quit then reports it. `ex_write`
                // performs the quit itself (synchronously after the write, or
                // deferred to the daemon ack in off-tick save mode) so the two
                // stay coupled across both paths.
                if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_write(&a, bang, Some(bang));
                }
            }
            "quitall" => self.ex_quit_all(bang),
            "wall" => {
                self.ex_write_all(bang);
            }
            "xall" => self.ex_write_quit_all(bang),
            "edit" => {
                if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_edit(&a, bang);
                }
            }
            // `:enew` takes no file: one would be dropped, so it fails loud.
            "enew" if !args.trim().is_empty() => self.echo("E488: Trailing characters"),
            "enew" => self.ex_enew(),
            "split" => {
                if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_split(SplitDir::Horizontal, &a);
                }
            }
            "vsplit" => {
                if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_split(SplitDir::Vertical, &a);
                }
            }
            "new" => self.ex_new(SplitDir::Horizontal, args),
            "vnew" => self.ex_new(SplitDir::Vertical, args),
            "close" => self.close_window(),
            "hide" => self.close_window(),
            "only" => self.only_window(),
            "terminal" => self.ex_terminal(args),
            // Toggle Helix's selection-first editing model on the editor (opt-in;
            // the Phase-5 plugin drives this the configurable way). Entered/left via
            // the mode's own state (see `editor::helix`).
            "helix" => {
                if self.mode.is_helix() {
                    self.leave_helix();
                } else {
                    self.enter_helix();
                }
            }
            "tabedit" => {
                if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_tabnew(&a);
                }
            }
            "tabclose" => self.close_tab_cmd(args),
            "tabonly" => self.tab_only(),
            "tabmove" => self.move_tab(args),
            // `:tabn[ext] [N | +N | -N | $]`: no argument is the next tab; otherwise the
            // target `:tabclose` takes (tab N, relative, the last).
            "tabnext" if args.trim().is_empty() => self.goto_tab_next(None),
            "tabnext" => match self.resolve_tab_arg(args) {
                Some(target) => self.switch_tab(target),
                None => self.echo(format!("E474: Invalid argument: {}", args.trim())),
            },
            // `:tabp[revious] [N]`: N tabs back.
            "tabprevious" if !args.trim().is_empty() && parse_opt_count_arg(args).is_none() => {
                self.echo(format!("E474: Invalid argument: {}", args.trim()))
            }
            "tabprevious" => self.goto_tab_prev(parse_opt_count_arg(args)),
            "tabfirst" => self.goto_tab_next(Some(1)),
            "tablast" => self.goto_tab_next(Some(self.focused_stack().tabs.len())),
            "tab" => self.ex_tab(args),
            "drop" => {
                if let Some(a) = self.expand_file_arg_or_echo(args) {
                    self.ex_drop(&a, false);
                }
            }
            "resize" => self.ex_resize(SplitDir::Horizontal, args),
            "vertical" => self.ex_vertical(args),
            // `:checkt[ime]` re-stats loaded buffers against disk and reloads
            // (autoread) or warns (W11/W12/E211) on an external change.
            "checktime" => self.checktime(args),
            "buffers" => self.ex_buffers(),
            "lspanels" => self.ex_lspanels(),
            "buffer" => {
                // `:{N}b` names the buffer by a leading count, like `:b N`.
                let lead = range_text.trim();
                let arg = if args.trim().is_empty()
                    && !lead.is_empty()
                    && lead.bytes().all(|b| b.is_ascii_digit())
                {
                    lead
                } else {
                    args
                };
                if let Some(id) = self.resolve_buffer(arg) {
                    // Honor 'switchbuf' (the `:ls`-then-`:b` navigation): under the
                    // default `usetab` a buffer already shown in another tab is focused
                    // there, like the picker / a jump; an empty 'switchbuf' swaps it
                    // into the current window.
                    self.switch_to_buffer_switchbuf(id);
                }
            }
            "bnext" => self.ex_bnext(parse_count_arg(args)),
            "bprevious" => self.ex_bprev(parse_count_arg(args)),
            "bfirst" => self.ex_bfirst(),
            "blast" => self.ex_blast(),
            "bdelete" => self.ex_bdelete(range.explicit, range_text, args, bang),
            // Quickfix / location-list ingest from a buffer. `:cbuffer` replaces the
            // list, `:caddbuffer` appends; the `:cget*` variants are identical here.
            // Every `:c*` has its `:l*` twin acting on the focused window's location
            // list. The optional argument is a buffer number; default current.
            "cbuffer" => self.ex_cbuffer(QfWhich::Quickfix, args, QfAction::New),
            "caddbuffer" => self.ex_cbuffer(QfWhich::Quickfix, args, QfAction::Add),
            "lbuffer" => {
                let which = self.loclist_which();
                self.ex_cbuffer(which, args, QfAction::New)
            }
            "laddbuffer" => {
                let which = self.loclist_which();
                self.ex_cbuffer(which, args, QfAction::Add)
            }
            // `:cfile`/`:cgetfile`/`:caddfile {file}` (+ `:l*`): read a file off disk
            // and parse it against `'errorformat'`. `:cfile` opens + jumps to the
            // first error, `:cgetfile` only fills, `:caddfile` appends silently.
            "cfile" => self.ex_cfile(QfWhich::Quickfix, args, QfAction::New, true, true),
            "cgetfile" => self.ex_cfile(QfWhich::Quickfix, args, QfAction::New, false, false),
            "caddfile" => self.ex_cfile(QfWhich::Quickfix, args, QfAction::Add, false, false),
            "lfile" => {
                let which = self.loclist_which();
                self.ex_cfile(which, args, QfAction::New, true, true)
            }
            "lgetfile" => {
                let which = self.loclist_which();
                self.ex_cfile(which, args, QfAction::New, false, false)
            }
            "laddfile" => {
                let which = self.loclist_which();
                self.ex_cfile(which, args, QfAction::Add, false, false)
            }
            // Quickfix window + navigation (and the location-list twins).
            "copen" => self.ex_qf_open(QfWhich::Quickfix, args),
            "cclose" => self.ex_qf_close(QfWhich::Quickfix),
            "cwindow" => self.ex_qf_window(QfWhich::Quickfix, args),
            "cc" => self.ex_qf_cc(QfWhich::Quickfix, qf_count(args, range_text)),
            "cnext" => self.ex_qf_step(
                QfWhich::Quickfix,
                true,
                qf_count(args, range_text).unwrap_or(1),
            ),
            "cprevious" => self.ex_qf_step(
                QfWhich::Quickfix,
                false,
                qf_count(args, range_text).unwrap_or(1),
            ),
            "cfirst" => self.ex_qf_first(QfWhich::Quickfix),
            "clast" => self.ex_qf_last(QfWhich::Quickfix),
            "cnfile" => self.ex_qf_step_file(
                QfWhich::Quickfix,
                true,
                qf_count(args, range_text).unwrap_or(1),
            ),
            "cpfile" => self.ex_qf_step_file(
                QfWhich::Quickfix,
                false,
                qf_count(args, range_text).unwrap_or(1),
            ),
            "colder" => self.ex_qf_history(
                QfWhich::Quickfix,
                false,
                qf_count(args, range_text).unwrap_or(1),
            ),
            "cnewer" => self.ex_qf_history(
                QfWhich::Quickfix,
                true,
                qf_count(args, range_text).unwrap_or(1),
            ),
            "lopen" => {
                let which = self.loclist_which();
                self.ex_qf_open(which, args);
            }
            "lclose" => {
                let which = self.loclist_which();
                self.ex_qf_close(which);
            }
            "lwindow" => {
                let which = self.loclist_which();
                self.ex_qf_window(which, args);
            }
            "ll" => {
                let which = self.loclist_which();
                self.ex_qf_cc(which, qf_count(args, range_text));
            }
            "lnext" => {
                let which = self.loclist_which();
                self.ex_qf_step(which, true, qf_count(args, range_text).unwrap_or(1));
            }
            "lprevious" => {
                let which = self.loclist_which();
                self.ex_qf_step(which, false, qf_count(args, range_text).unwrap_or(1));
            }
            "lfirst" => {
                let which = self.loclist_which();
                self.ex_qf_first(which);
            }
            "llast" => {
                let which = self.loclist_which();
                self.ex_qf_last(which);
            }
            "lnfile" => {
                let which = self.loclist_which();
                self.ex_qf_step_file(which, true, qf_count(args, range_text).unwrap_or(1));
            }
            "lpfile" => {
                let which = self.loclist_which();
                self.ex_qf_step_file(which, false, qf_count(args, range_text).unwrap_or(1));
            }
            "lolder" => {
                let which = self.loclist_which();
                self.ex_qf_history(which, false, qf_count(args, range_text).unwrap_or(1));
            }
            "lnewer" => {
                let which = self.loclist_which();
                self.ex_qf_history(which, true, qf_count(args, range_text).unwrap_or(1));
            }
            // `:vimgrep[!] /{pat}/[gj] {file}…` (no external process — searches with
            // the active `'regexsyntax'` engine). `:vimgrepadd` appends; `:lvimgrep`
            // populates the focused window's location list.
            "vimgrep" | "vimgrepadd" => {
                let action = if name.starts_with("vimgrepa") {
                    QfAction::Add
                } else {
                    QfAction::New
                };
                self.ex_vimgrep(QfWhich::Quickfix, args, action);
            }
            "lvimgrep" | "lvimgrepadd" => {
                let action = if name.starts_with("lvimgrepa") {
                    QfAction::Add
                } else {
                    QfAction::New
                };
                let which = self.loclist_which();
                self.ex_vimgrep(which, args, action);
            }
            // `:lua {chunk}` runs the chunk; `:lua= {expr}` is the `:=` shorthand
            // spelled out (pretty-print the expression, then open `:messages`).
            "lua" => match args.strip_prefix('=') {
                Some(expr) => self.print_lua_expr(expr),
                None => self.lua_queue.push(args.to_string()),
            },
            "sleep" => match parse_sleep(args) {
                Ok(ms) => self.pending_sleep = Some(ms),
                Err(e) => self.echo(e),
            },
            // `:messages` opens the history panel; `:messages clear` empties it
            // (neovim's only argument — anything else is rejected loud).
            "messages" => match args.trim() {
                "" => self.ex_messages(),
                "clear" => self.ex_messages_clear(),
                other => self.echo(format!("E474: Invalid argument: {other}")),
            },
            // `:ec[ho]` evaluates its argument as a Vim expression and shows the
            // result on the message line *without* recording it in `:messages`;
            // `:echom[sg]` records it (the history-keeping form); `:echoe[rr]`
            // shows it as an error (also recorded).
            "echo" => self.ex_echo(args, EchoKind::Transient),
            "echomsg" => self.ex_echo(args, EchoKind::Message),
            "echoerr" => self.ex_echo(args, EchoKind::Error),
            "version" => self.ex_version(),
            "registers" => self.ex_registers(args),
            "marks" => self.ex_marks(args),
            "jumps" => self.ex_jumps(args),
            "changes" => self.ex_changes(args),
            // The `:set` family shares one handler, distinguished by which tier of a
            // buffer-local option it writes (vim's global-local model): `:set` writes the
            // global value AND the current buffer's, `:setlocal` only the buffer's, and
            // `:setglobal` only the global value new buffers are born from.
            "set" => self.ex_set(args, crate::options::SetScope::Both),
            "setlocal" => self.ex_set(args, crate::options::SetScope::Local),
            "setglobal" => self.ex_set(args, crate::options::SetScope::Global),
            // `:setf[iletype] {ft}` forces the buffer's filetype (and thus its
            // treesitter language), equivalent to `:set filetype={ft}`. The
            // no-Lua way to highlight a buffer the extension table misses.
            "setfiletype" => self.ex_setfiletype(args),
            // `:u[ndo]` undoes one change; `:undo {N}` jumps to the state with
            // sequence number N (anywhere in the tree). `:red[o]` redoes one.
            "undo" => match args.trim() {
                "" => self.undo(),
                n => match n.parse::<u64>() {
                    Ok(seq) => self.undo_to_seq(seq),
                    Err(_) => self.echo(format!("E488: Trailing characters: {n}")),
                },
            },
            // `:red[o]` redoes one change; it takes no count (vim's doesn't either).
            "redo" if !args.trim().is_empty() => self.echo("E488: Trailing characters"),
            "redo" => self.redo(),
            // `:undol[ist]` lists the tree's branch tips. Its abbreviations start at
            // `undol` — `:u`…`:undo` are the undo command above, as in vim.
            "undolist" => self.ex_undolist(),
            // `:ea[rlier]` / `:lat[er]` — travel the undo states by count (the ex form
            // of `g-` / `g+`).
            "earlier" => self.ex_undo_travel(args, true),
            "later" => self.ex_undo_travel(args, false),
            "nohlsearch" => self.search_active = false,
            name if is_substitute_name(name) => self.ex_substitute(range, args),
            // `:[range]g[!]/pat/cmd` runs `cmd` on every line matching `pat`
            // (default range = whole file); `:g!` and `:v` invert to non-matching.
            "global" => self.ex_global(range, bang, args),
            "vglobal" => self.ex_global(range, true, args),
            "delete" => self.ex_delete(range, args),
            // `:[range]m[ove] {addr}` / `:[range]co[py] {addr}` (`:t` is `:copy`)
            // relocate / duplicate the range below the addressed line.
            "move" => self.ex_move(range, args),
            "copy" => self.ex_copy(range, args),
            "print" => self.ex_print(range),
            // `:[line]pu[t] [x]` inserts register `x` (default unnamed) as whole
            // lines below the addressed line — always linewise, regardless of the
            // register's own kind. `:put!` inserts above instead.
            "put" => {
                // Line `0` ("above the first line") is legal for `:put`, but the
                // range parse clamps it into line 1; recover it from the raw text.
                let addr = range_text.trim();
                let mut i = 0;
                let line_zero = range.explicit
                    && matches!(
                        self.parse_ex_address_raw(addr, &mut i, self.cursor.line),
                        Ok(Some(-1))
                    )
                    && i == addr.len();
                if line_zero {
                    self.ex_put(range, args, true);
                } else {
                    self.ex_put(range, args, bang);
                }
            }
            // `:hi clear` resets the registry to defaults (empty); other `:hi`
            // forms are no-ops — catppuccin defines groups via the API, not `:hi`.
            "highlight" => self.ex_highlight(args),
            // `:help` / `:helpt[ags]` are intentionally NOT handled here: help is the
            // prelude's `btv.help`, so they defer to the server (below), which runs the
            // Lua command registered under the canonical name.
            // `:wsh[ada]` / `:rsh[ada][!]` — the explicit shada flush / reload. The
            // store lives in the server (behind the `ShadaStore` seam), so these only
            // *enqueue* a request the server drains after the tick; they never no-op.
            "wshada" => self.ex_wshada(args),
            "rshada" => self.ex_rshada(bang, args),
            // Unknown to the core: defer to the server, which resolves it
            // against Lua user commands (or reports the unknown-command error).
            // An *explicit* address (`:'<,'>LspCodeAction`) rides along resolved —
            // only the core can resolve it, and a range-taking server command
            // (`:LspCodeAction`) would otherwise silently act on the cursor line.
            _ => self.deferred_commands.push(DeferredCmd::Server {
                cmd: rest.to_string(),
                range: range.explicit.then_some((range.lo, range.hi)),
            }),
        }
    }

    /// Take commands away from this editor (an app embedding it doesn't want `:edit`,
    /// say): each, by any spelling (`e` disables `edit`), is refused from then on, on
    /// every route — typed, from a mapping, from a plugin's `btv.cmd`. Replaces the set.
    pub fn set_disabled_commands<I, S>(&mut self, names: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.disabled_commands = names
            .into_iter()
            .map(|name| crate::ex_names::canonical_or_self(name.as_ref()).to_owned())
            .collect();
    }

    /// Whether the command `name` (any spelling) is disabled in this editor.
    pub fn command_disabled(&self, name: &str) -> bool {
        !self.disabled_commands.is_empty()
            && self
                .disabled_commands
                .contains(crate::ex_names::canonical_or_self(name))
    }

    /// Every spelling of every disabled command (`edit` gives `e` and `edit`), for
    /// the Lua side, which has no spelling table of its own.
    pub fn disabled_command_spellings(&self) -> Vec<String> {
        let mut spellings: Vec<String> = self
            .disabled_commands
            .iter()
            .flat_map(|name| crate::ex_names::spellings_of(name))
            .map(str::to_owned)
            .collect();
        spellings.sort();
        spellings
    }

    /// Refuse the command `typed` if it's disabled, saying so: `E5800`, an error, so
    /// it also stops the rest of a `|` chain. Whether it was refused. The server asks
    /// too, for the name it reads off a deferred command line (a user command's name
    /// runs past the letters the core reads: `:Run2`).
    pub fn refuse_disabled(&mut self, typed: &str) -> bool {
        if !self.command_disabled(typed) {
            return false;
        }
        self.echo(format!("E5800: :{typed} is disabled in this editor"));
        true
    }

    /// `:={expr}` / `:lua= {expr}` — the shorthand for `:lua vim.print({expr})`.
    /// Queues the pretty-print as a Lua chunk (so `{expr}` is evaluated by the Lua
    /// runtime, not the Vim-expression evaluator) and arms the follow-up that opens
    /// the `:messages` panel once the value has been recorded. An empty expression
    /// (`:=` alone) is a no-op, matching `:lua` with no chunk.
    fn print_lua_expr(&mut self, expr: &str) {
        let expr = expr.trim();
        if expr.is_empty() {
            return;
        }
        self.lua_queue.push(format!("vim.print({expr})"));
        self.open_messages_after_lua = true;
    }

    /// `:echo` / `:echomsg` / `:echoerr` — evaluate the argument as a Vim
    /// expression and surface the result per `kind`. A `:echo` sets only the
    /// message line (not the history); `:echomsg`/`:echoerr` go through
    /// [`Editor::echo`], which records them. An evaluation error is always shown
    /// (and recorded) as the error it is.
    fn ex_echo(&mut self, args: &str, kind: EchoKind) {
        match expr::eval_echo(args) {
            Ok(text) => match kind {
                EchoKind::Transient => {
                    self.message_error = false;
                    self.message = text;
                }
                EchoKind::Message => self.echo(text),
                EchoKind::Error => self.echo_err(text),
            },
            Err(e) => self.echo(e),
        }
    }

    /// `:wshada` — flush this instance's shada store now. Core can't write the
    /// store (it lives behind the server's `ShadaStore` seam), so this enqueues a
    /// [`ShadaRequest::Write`] the server drains after the tick. A filename argument
    /// (neovim's `:wshada {file}`) is not supported — we always write *this*
    /// instance's store — and is rejected loudly rather than silently ignored.
    fn ex_wshada(&mut self, args: &str) {
        if !args.trim().is_empty() {
            self.echo(
                "E474: :wshada to a named file is not supported (writes this instance's store)",
            );
            return;
        }
        self.pending_shada.push(ShadaRequest::Write);
    }

    /// `:rshada[!]` — re-read the shada store(s) into the running session. Enqueues a
    /// [`ShadaRequest::Read`] (the server re-merges every readable store and applies
    /// it); the `!` overwrites conflicting live registers, otherwise empty slots are
    /// filled. A filename argument is rejected loudly, as for `:wshada`.
    fn ex_rshada(&mut self, bang: bool, args: &str) {
        if !args.trim().is_empty() {
            self.echo(
                "E474: :rshada from a named file is not supported (reads this instance's store)",
            );
            return;
        }
        self.pending_shada
            .push(ShadaRequest::Read { replace: bang });
    }

    /// Consume any leading range from `cmd`, resolving addresses against the
    /// cursor and buffer. Returns the resolved 0-based inclusive range
    /// (defaulting to the current line when no address is present) and the
    /// remaining command text. Fails loud on a backwards range, an unset mark,
    /// or a malformed address — never silently swaps or guesses.
    fn parse_ex_range<'a>(&self, cmd: &'a str) -> Result<(ExRange, &'a str), String> {
        let bytes = cmd.as_bytes();
        let cur = self.cursor.line;

        // `%` is the whole file (`1,$`) and stands alone.
        if bytes.first() == Some(&b'%') {
            let range = ExRange {
                lo: 0,
                hi: self.last_line(),
                explicit: true,
            };
            return Ok((range, &cmd[1..]));
        }

        let mut i = 0;
        let first = self.parse_ex_address(cmd, &mut i, cur)?;
        let has_sep = matches!(bytes.get(i), Some(b',') | Some(b';'));
        if first.is_none() && !has_sep {
            // No address at all — the range defaults to the current line.
            let range = ExRange {
                lo: cur,
                hi: cur,
                explicit: false,
            };
            return Ok((range, cmd));
        }

        let lo = first.unwrap_or(cur);
        let hi = if has_sep {
            // `;` moves the cursor to the first address before resolving the
            // second; `,` resolves the second against the original cursor.
            let base = if bytes[i] == b';' { lo } else { cur };
            i += 1;
            self.parse_ex_address(cmd, &mut i, base)?.unwrap_or(cur)
        } else {
            lo
        };

        if lo > hi {
            return Err("E493: Backwards range given".to_string());
        }
        let range = ExRange {
            lo,
            hi,
            explicit: true,
        };
        Ok((range, &cmd[i..]))
    }

    /// Parse one ex address at `*i`: an optional base (`.`, `$`, `N`, `'m`)
    /// followed by any number of `+N` / `-N` offsets (a bare `+`/`-` counts as
    /// 1). `base` is the line a relative address (one with no explicit base, or
    /// a `.`) is measured from. Advances `*i` past what it consumes and returns
    /// the resolved 0-based line clamped to the buffer, or `None` when no
    /// address token is present.
    fn parse_ex_address(
        &self,
        cmd: &str,
        i: &mut usize,
        base: usize,
    ) -> Result<Option<usize>, String> {
        let raw = self.parse_ex_address_raw(cmd, i, base)?;
        Ok(raw.map(|line| line.clamp(0, self.last_line() as i64) as usize))
    }

    /// The body of [`Self::parse_ex_address`], before the clamp to the buffer.
    /// Kept separate because a *destination* address (`:move` / `:copy`) has one
    /// extra legal value the range form doesn't: line `0`, "above the first
    /// line", which resolves to `-1` here and would otherwise clamp into line 1.
    fn parse_ex_address_raw(
        &self,
        cmd: &str,
        i: &mut usize,
        base: usize,
    ) -> Result<Option<i64>, String> {
        let bytes = cmd.as_bytes();
        let start = *i;
        let mut line = base as i64;
        let mut have_base = false;

        match bytes.get(*i) {
            Some(b'.') => {
                *i += 1;
                have_base = true;
            }
            Some(b'$') => {
                line = self.last_line() as i64;
                *i += 1;
                have_base = true;
            }
            // A `'{mark}` range address (`:'a,'bd`, the `:'<,'>` of a visual
            // selection). The next byte names the mark; resolve it to its line via
            // the same store the `` `{x} `` jump reads (buffer-local marks and the
            // automatic `'<`/`'>`/`'.`/… specials). An unset or unknown mark fails
            // loud (*E20*) rather than resolving to a bogus line.
            Some(b'\'') => {
                let name = bytes.get(*i + 1).map(|&b| b as char);
                match name.and_then(|n| self.mark_position(n)) {
                    Some(cursor) => {
                        line = cursor.line as i64;
                        *i += 2;
                        have_base = true;
                    }
                    None => return Err("E20: Mark not set".to_string()),
                }
            }
            Some(c) if c.is_ascii_digit() => {
                let mut n = 0i64;
                while let Some(d) = bytes.get(*i).filter(|b| b.is_ascii_digit()) {
                    // Saturate: an absurdly wide address must clamp to the last
                    // line below, not overflow (a debug-build panic).
                    n = n.saturating_mul(10).saturating_add(i64::from(d - b'0'));
                    *i += 1;
                }
                line = n - 1; // 1-based source line -> 0-based index
                have_base = true;
            }
            _ => {}
        }

        let mut have_offset = false;
        while let Some(&sign) = bytes.get(*i).filter(|b| matches!(b, b'+' | b'-')) {
            *i += 1;
            let mut n = 0i64;
            let mut digits = false;
            while let Some(d) = bytes.get(*i).filter(|b| b.is_ascii_digit()) {
                // Saturating, as for the base address above.
                n = n.saturating_mul(10).saturating_add(i64::from(d - b'0'));
                *i += 1;
                digits = true;
            }
            if !digits {
                n = 1;
            }
            line = if sign == b'+' {
                line.saturating_add(n)
            } else {
                line.saturating_sub(n)
            };
            have_offset = true;
        }

        if !have_base && !have_offset {
            *i = start;
            return Ok(None);
        }
        Ok(Some(line))
    }

    /// The pattern a *still-being-typed* `:` command line would match, with the
    /// line range it applies to — vim's `'incsearch'` preview extended to the
    /// pattern commands: `:[range]s/{pat}…` and `:[range]g[!]/{pat}/…` (plus
    /// `:v`). Returns `(pattern, lo, hi)` with `lo`/`hi` the resolved 0-based
    /// inclusive range (`:g`'s default is the whole file, `:s`'s the current
    /// line). An empty typed pattern (`:%s//`) falls back to the last search and
    /// a bare `:s` to the last substitute's pattern — what submitting would run.
    /// `None` when the line isn't one of those commands, has no usable pattern,
    /// or carries a malformed range.
    /// The live `:` command line split as far as every preview path needs: past
    /// the leading `:`/spaces and the address range, the alphabetic command name,
    /// and the argument with any `!` stripped. The name is split by hand rather
    /// than through `split_ex`: that trims the argument, and a trailing space is
    /// part of a pattern being typed (`:%s/foo ` must preview `"foo "`, not
    /// `"foo"`). `None` on a malformed range.
    fn cmdline_ex_parts(&self) -> Option<(ExRange, &str, &str)> {
        let cmd = self.cmdline.trim_start_matches([':', ' ']);
        let (range, rest) = self.parse_ex_range(cmd).ok()?;
        let rest = rest.trim_start();
        let name_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let after = &rest[name_len..];
        let args = after.strip_prefix('!').unwrap_or(after).trim_start();
        Some((range, &rest[..name_len], args))
    }

    pub(crate) fn ex_preview_pattern(&self) -> Option<(String, usize, usize)> {
        let (range, name, args) = self.cmdline_ex_parts()?;

        let subst = is_substitute_name(name);
        let global = ex_name_matches(name, "global", 1) || ex_name_matches(name, "vglobal", 1);
        if !subst && !global {
            return None;
        }

        let pat = match subst_delim(args) {
            Some(d) => {
                let body = &args[d.len_utf8()..];
                if subst {
                    // Once the replacement half has been opened (`:s/pat/…`), the
                    // richer diff preview (`refresh_subst_preview`) owns the match —
                    // showing the removed text struck through and the replacement
                    // inline — so the plain yellow pattern highlight yields to it.
                    if has_unescaped_delim(body, d) {
                        return None;
                    }
                    split_substitute(body, d).0
                } else {
                    split_global(body, d).0
                }
            }
            // A bare `:s` (or `:s{flags}`) repeats the last substitute's pattern.
            None if subst => self.last_substitute.as_ref()?.0.clone(),
            None => return None,
        };
        let pattern = if pat.is_empty() {
            self.last_search.as_ref()?.0.clone()
        } else {
            pat
        };
        if pattern.is_empty() {
            return None;
        }

        let (lo, hi) = if range.explicit {
            (range.lo, range.hi)
        } else if global {
            (0, self.last_line())
        } else {
            (self.cursor.line, self.cursor.line)
        };
        Some((pattern, lo, hi))
    }

    /// Whether the command line is a substitute whose **replacement half is open**
    /// (`:s/pat/…`), i.e. the diff overlay ([`refresh_subst_preview`]) owns the
    /// matches. A structural check only — unlike [`subst_preview`] it never compiles
    /// the pattern, so it still holds for a mid-edit (not-yet-valid) pattern. The
    /// hlsearch projection consults it to stay silent while the diff overlay is live,
    /// rather than leaking a prior `/search`'s stale highlight underneath it.
    pub(crate) fn subst_preview_active(&self) -> bool {
        if self.mode != Mode::Command || self.cmdline_kind != CmdlineKind::Ex {
            return false;
        }
        // An opening delimiter whose replacement half has actually opened (a second
        // unescaped delimiter typed) — the same gate `subst_preview` uses.
        self.cmdline_ex_parts()
            .filter(|(_, name, _)| is_substitute_name(name))
            .and_then(|(_, _, args)| open_subst_body(args))
            .is_some()
    }

    /// The resolved live `:s/pat/rep/flags` **replacement preview**, once a
    /// substitute command line has opened its replacement half (`:s/pat/…`).
    /// Returns the compiled pattern, the (tilde-expanded) replacement, whether the
    /// `g` flag is set, and the resolved 0-based inclusive line range — everything
    /// [`refresh_subst_preview`](Self::refresh_subst_preview) needs to lay the diff
    /// overlay. `None` when the line isn't such a substitute, when the pattern can't
    /// be resolved / compiled (still mid-edit), or when `'incsearch'` is off.
    fn subst_preview(&self) -> Option<(SearchRegex, String, bool, usize, usize)> {
        // Only a live, focused ex command line previews; the mode/kind guard also
        // makes the teardown callers a clean no-op once the line has closed.
        if !self.options.incsearch
            || self.mode != Mode::Command
            || self.cmdline_kind != CmdlineKind::Ex
        {
            return None;
        }
        let (range, name, args) = self.cmdline_ex_parts()?;
        if !is_substitute_name(name) {
            return None;
        }
        // An opening delimiter, and its replacement half actually opened.
        let (delim, body) = open_subst_body(args)?;
        let (pat, rep, flags) = split_substitute(body, delim);
        // Empty pattern reuses the last search pattern — what submitting would run.
        let pattern = if pat.is_empty() {
            self.last_search.as_ref()?.0.clone()
        } else {
            pat
        };
        if pattern.is_empty() {
            return None;
        }
        // `~` recalls the previous replacement; a bare `~` with no history drops the
        // added side (deleted-only is still a useful preview) rather than erroring.
        let prev_rep = self.last_substitute.as_ref().map(|(_, r, _)| r.clone());
        let rep = expand_tilde(&rep, prev_rep.as_deref()).unwrap_or_default();
        // Only `g` (every match on a line) and `i`/`I` (force case) change what the
        // preview shows; a trailing space / count / other flag ends the flag run.
        let mut global = false;
        let mut icase: Option<bool> = None;
        for b in flags.bytes() {
            match b {
                b'g' => global = true,
                b'i' => icase = Some(true),
                b'I' => icase = Some(false),
                b' ' | b'\t' | b'0'..=b'9' => break,
                _ => {}
            }
        }
        let ignorecase = icase.unwrap_or_else(|| self.search_ignorecase(&pattern));
        let re = SearchRegex::compile(&pattern, ignorecase, self.search_engine()).ok()?;
        let (lo, hi) = if range.explicit {
            (range.lo, range.hi)
        } else {
            (self.cursor.line, self.cursor.line)
        };
        Some((re, rep, global, lo, hi))
    }

    /// Recompute the live `:s` replacement diff overlay ([`SUBST_PREVIEW_NS`]) from
    /// the command line: clear the previous marks, then — while a substitute command
    /// line has its replacement half open — lay a `BtvSubstituteDelete` range over
    /// every match with an inline `BtvSubstituteAdd` `virt_text` holding the
    /// replacement spliced in right after it. Called wherever the command line
    /// changes, and (as a pure teardown) when it closes. A no-op teardown when the
    /// line isn't such a substitute.
    pub(crate) fn refresh_subst_preview(&mut self) {
        self.clear_subst_preview();
        let Some((re, rep, global, lo, hi)) = self.subst_preview() else {
            return;
        };
        // Only visible rows are ever painted, so a mark cap keeps a `:%s` over a
        // giant file cheap while still covering any realistic viewport.
        const MAX_MARKS: usize = 1000;
        let hi = hi.min(self.buffer().line_count().saturating_sub(1));
        // A `\=` preview compiles per keystroke (microseconds). One that will not
        // compile simply previews nothing — the real `:s` is what reports the
        // error, rather than echoing on every character typed.
        let expr = subst_expr_src(&rep).map(str::to_string);
        let handle = match &expr {
            Some(src) => match self.sandbox_compile(src, &["m", "lnum"]) {
                Ok(h) => Some(h),
                Err(_) => return,
            },
            None => None,
        };
        self.with_sandbox(|ed, sb| {
            let mut marks = 0usize;
            'lines: for l in lo..=hi {
                let line = ed.buffer().line(l);
                let line_start = ed.buffer().line_start(l);
                let mut from = 0;
                loop {
                    let mut call = |groups: &[Option<&str>]| match sb.as_mut() {
                        Some(engine) => engine.call_subst(
                            handle.expect("a handle exists whenever the expression form is used"),
                            groups,
                            l + 1,
                        ),
                        None => Err(SandboxError::Unavailable),
                    };
                    let mut repl_src = match handle {
                        Some(_) => Repl::Expr(&mut call),
                        None => Repl::Template(&rep),
                    };
                    let (s, e, repl) = match re.match_replacement(&line, from, &mut repl_src) {
                        Ok(Some(v)) => v,
                        Ok(None) => break,
                        // An erroring expression stops the preview entirely.
                        Err(_) => break 'lines,
                    };
                    ed.set_subst_preview_marks(line_start + s, line_start + e, &repl);
                    marks += 1 + usize::from(!repl.is_empty() && !repl.contains('\n'));
                    if marks >= MAX_MARKS {
                        break 'lines;
                    }
                    if !global {
                        break;
                    }
                    // Step past this match; a zero-width match advances one char so the
                    // scan can't spin in place.
                    from = if e > s {
                        e
                    } else {
                        match line[e..].chars().next() {
                            Some(c) => e + c.len_utf8(),
                            None => break,
                        }
                    };
                    if from > line.len() {
                        break;
                    }
                }
            }
        });
        if let Some(h) = handle {
            self.sandbox_release(h);
        }
    }

    /// Lay one match's diff overlay into [`SUBST_PREVIEW_NS`]: a
    /// `BtvSubstituteDelete` range over the matched bytes `[start, end)` (the
    /// removed side, struck through) and — when `repl` is non-empty and single
    /// line — an inline `BtvSubstituteAdd` `virt_text` at `end` holding the
    /// replacement (the added side). A `\r`-splitting replacement can't be shown
    /// inline (it would split the row), so only its removed side is drawn. Shared
    /// by the typed-line preview ([`refresh_subst_preview`](Self::refresh_subst_preview))
    /// and the `:s///c` confirm walk's current match.
    fn set_subst_preview_marks(&mut self, start: usize, end: usize, repl: &str) {
        let bid = self.cur_buffer();
        let buf = &mut self.buffers.get_mut(bid).buffer;
        buf.extmarks.set(
            SUBST_PREVIEW_NS,
            None,
            start,
            Some(end),
            Some("BtvSubstituteDelete".to_string()),
            DEFAULT_PRIORITY,
            None,
        );
        if !repl.is_empty() && !repl.contains('\n') {
            let decor = VirtDecor {
                virt_text: vec![VirtChunk {
                    text: repl.to_string(),
                    hl_group: Some("BtvSubstituteAdd".to_string()),
                }],
                virt_text_pos: VirtTextPos::Inline,
                ..VirtDecor::default()
            };
            buf.extmarks.set(
                SUBST_PREVIEW_NS,
                None,
                end,
                None,
                None,
                DEFAULT_PRIORITY,
                Some(Box::new(decor)),
            );
        }
    }

    /// Clear the `:s` diff overlay ([`SUBST_PREVIEW_NS`]) from the current buffer.
    fn clear_subst_preview(&mut self) {
        let bid = self.cur_buffer();
        self.buffers
            .get_mut(bid)
            .buffer
            .extmarks
            .clear(SUBST_PREVIEW_NS, None);
    }

    /// The current `:s///c` match as `(line, byte_start)` while a confirm prompt is
    /// showing — for the renderer to drop the plain match highlight on it so the
    /// diff overlay (`set_subst_preview_marks`) reads cleanly. `None` when no
    /// confirm walk is paused on a match.
    pub(crate) fn subst_confirm_current(&self) -> Option<(usize, usize)> {
        let sc = self.subst_confirm.as_ref()?;
        sc.cur.as_ref().map(|(s, _, _)| (sc.line, *s))
    }

    /// `:[range]s/{pat}/{rep}/[flags] [count]` — substitute matches of `pat`
    /// with `rep` over the range (canonical regex, the `/`-search dialect).
    /// Flags: `g` (every match on a line), `i`/`I` (force ignore/match case),
    /// `n` (count only, no edit). Fails loud on a bad delimiter, an unknown
    /// flag, the not-yet-built `c` flag, an invalid pattern, or no match.
    fn ex_substitute(&mut self, range: ExRange, args: &str) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let spec = args.trim();
        match spec.chars().next() {
            // No delimiter: a bare `:s` (or `:s {flags} [count]`) repeats the last
            // substitute with its flags reset — only freshly given flags apply.
            // An alphanumeric first char is a flag/count, not a delimiter.
            None => self.repeat_substitute(range, "", false),
            Some(c) if c.is_alphanumeric() => self.repeat_substitute(range, spec, false),
            Some('\\') | Some('"') => {
                self.echo("E146: Regular expressions can't be delimited by letters");
            }
            Some(delim) => {
                let (pat, rep, flags) = split_substitute(&spec[delim.len_utf8()..], delim);
                self.run_substitute(range, pat, rep, &flags);
            }
        }
    }

    /// Repeat the last `:substitute` — bare `:s`, `:&` (`keep_flags` false), or
    /// `:&&` (`keep_flags` true). `extra` carries any freshly typed flags/count;
    /// `&&` keeps the previous flags (prepended), the others reset them.
    fn repeat_substitute(&mut self, range: ExRange, extra: &str, keep_flags: bool) {
        let Some((pat, rep, prev_flags)) = self.last_substitute.clone() else {
            self.echo("E33: No previous substitute regular expression");
            return;
        };
        let flag_spec = if keep_flags {
            format!("{prev_flags}{extra}")
        } else {
            extra.to_string()
        };
        self.run_substitute(range, pat, rep, &flag_spec);
    }

    /// The substitute engine shared by `:s/pat/rep/flags` and the repeat forms.
    /// `pat` empty reuses the last search/substitute pattern; a `~` in `rep`
    /// expands to the previous replacement. Records the (resolved) substitute for
    /// later repeats — even on a no-match, matching vim.
    fn run_substitute(&mut self, range: ExRange, pat: String, rep: String, flag_spec: &str) {
        // Parse flag letters, then an optional trailing count.
        let mut global = false;
        let mut nflag = false;
        let mut confirm = false;
        let mut icase: Option<bool> = None;
        let tail = flag_spec.trim();
        let tb = tail.as_bytes();
        let mut k = 0;
        while k < tb.len() {
            match tb[k] {
                b'g' => global = true,
                b'i' => icase = Some(true),
                b'I' => icase = Some(false),
                b'n' => nflag = true,
                b'c' => confirm = true,
                b' ' | b'\t' | b'0'..=b'9' => break,
                _ => {
                    self.echo(format!("E488: Trailing characters: {}", &tail[k..]));
                    return;
                }
            }
            k += 1;
        }
        let flag_letters = tail[..k].to_string();
        let rest = tail[k..].trim();
        let count = if rest.is_empty() {
            None
        } else {
            match rest.parse::<usize>() {
                Ok(n) if n > 0 => Some(n),
                _ => {
                    self.echo(format!("E488: Trailing characters: {rest}"));
                    return;
                }
            }
        };

        // An empty pattern reuses the last search/substitute pattern.
        let pattern = if pat.is_empty() {
            match self.last_search.as_ref() {
                Some((p, _, _)) => p.clone(),
                None => {
                    self.echo("E35: No previous regular expression");
                    return;
                }
            }
        } else {
            pat
        };
        // A `~` in the replacement recalls the previous replacement — resolved
        // before this substitute overwrites the remembered state.
        let prev_rep = self.last_substitute.as_ref().map(|(_, r, _)| r.clone());
        let rep = match expand_tilde(&rep, prev_rep.as_deref()) {
            Ok(r) => r,
            Err(()) => {
                self.echo("E33: No previous substitute regular expression");
                return;
            }
        };
        let ignorecase = icase.unwrap_or_else(|| self.search_ignorecase(&pattern));
        let re = match SearchRegex::compile(&pattern, ignorecase, self.search_engine()) {
            Ok(re) => re,
            Err(e) => {
                self.echo(e);
                return;
            }
        };
        // Remember this substitute (resolved pattern, expanded replacement, flag
        // letters) for bare `:s` / `:&` / `:&&` and `~`. vim repeats even a
        // substitute that matched nothing, so record before the match pass.
        self.last_substitute = Some((pattern.clone(), rep.clone(), flag_letters));

        // A trailing count restricts the edit to `count` lines from the range's
        // last line (vim semantics), overriding the range's start.
        let (lo, hi) = match count {
            // `c >= 1` is guaranteed by the parse; saturate so a huge count means
            // "through the last line" instead of overflowing before the clamp.
            Some(c) => (
                range.hi,
                range.hi.saturating_add(c - 1).min(self.last_line()),
            ),
            None => (range.lo, range.hi),
        };

        // `n` reports the match count and edits nothing.
        if nflag {
            let (mut matches, mut nlines) = (0usize, 0usize);
            for l in lo..=hi {
                let m = re.find_all(&self.buffer().line(l)).len();
                if m > 0 {
                    matches += m;
                    nlines += 1;
                }
            }
            if matches == 0 {
                self.echo(format!("E486: Pattern not found: {pattern}"));
            } else {
                self.echo(fmt_subst_report(matches, "match", "matches", nlines));
                self.set_substitute_search(pattern);
            }
            return;
        }

        // `c` runs the same range interactively, prompting before each match.
        // `n` takes precedence above (vim: a counting pass never prompts).
        if confirm {
            self.begin_subst_confirm(re, rep, global, pattern, lo, hi);
            return;
        }

        // A `\=` replacement is a sandbox expression. Compile it *before* the edit
        // pass, so an expression that will not compile aborts with the buffer
        // untouched rather than partway through.
        let handle = match subst_expr_src(&rep) {
            Some(src) => match self.sandbox_compile(src, &["m", "lnum"]) {
                Ok(h) => Some(h),
                Err(err) => {
                    self.echo(format!("E1300: {err}"));
                    return;
                }
            },
            None => None,
        };

        // Edit pass. A `\r` in the replacement splits a line into several, so a
        // running `added` offset keeps later original lines pointing at the
        // right (shifted) index.
        let (subs, nlines, last_changed, failure, added) = self.with_sandbox(|ed, sb| {
            let (mut subs, mut nlines) = (0usize, 0usize);
            let mut added = 0i64;
            let mut last_changed: Option<usize> = None;
            let mut pushed = false;
            let mut failure: Option<(usize, SandboxError)> = None;
            for orig in lo..=hi {
                let idx = (orig as i64 + added) as usize;
                let old = ed.buffer().line(idx);
                let mut call = |groups: &[Option<&str>]| match sb.as_mut() {
                    Some(engine) => engine.call_subst(
                        handle.expect("a handle exists whenever the expression form is used"),
                        groups,
                        idx + 1,
                    ),
                    None => Err(SandboxError::Unavailable),
                };
                let mut repl = match handle {
                    Some(_) => Repl::Expr(&mut call),
                    None => Repl::Template(&rep),
                };
                let (new_text, n) = match re.substitute_line(&old, &mut repl, global) {
                    Ok(v) => v,
                    Err(err) => {
                        failure = Some((idx, err));
                        break;
                    }
                };
                if n == 0 {
                    continue;
                }
                if !pushed {
                    ed.push_undo();
                    pushed = true;
                }
                let start = ed.buffer().line_start(idx);
                ed.buffer_mut().remove(start..start + old.len());
                ed.buffer_mut().insert(start, &new_text);
                let extra = new_text.matches('\n').count();
                added += extra as i64;
                subs += n;
                nlines += 1;
                last_changed = Some(idx + extra);
            }
            (subs, nlines, last_changed, failure, added)
        });
        if let Some(h) = handle {
            self.sandbox_release(h);
        }
        // A failing expression aborts the run. Whatever it substituted first is a
        // single undo step, so one `u` reverts the partial run.
        if let Some((idx, err)) = failure {
            self.buffer_mut().normalize();
            self.echo(format!("E1300: line {}: {err}", idx + 1));
            return;
        }

        let Some(last) = last_changed else {
            self.echo(format!("E486: Pattern not found: {pattern}"));
            return;
        };
        self.buffer_mut().normalize();
        // vim's `do_sub`: `` `[ `` / `` `] `` in column 0 of the range's first and
        // (shifted) last lines.
        let range_end = (hi as i64 + added).max(lo as i64) as usize;
        self.set_change_marks((lo, 0), (range_end.min(self.last_line()), 0));
        self.cursor.line = last;
        self.cursor.col = self.first_non_blank(last);
        self.clamp_cursor();
        self.set_substitute_search(pattern);

        // vim stays silent for a single substitution on a single line.
        if subs != 1 || nlines != 1 {
            self.echo(fmt_subst_report(
                subs,
                "substitution",
                "substitutions",
                nlines,
            ));
        }
    }

    /// Record `pattern` as the last-used search pattern (so `n` and `hlsearch`
    /// pick it up after a `:s`, matching vim) and light up the highlight.
    fn set_substitute_search(&mut self, pattern: String) {
        self.last_search = Some((pattern, SearchDir::Forward, SearchOffset::None));
        self.search_active = true;
    }

    /// `:[range]g[!]/{pat}/{cmd}` — run `cmd` (an ex command) on every line of the
    /// range matching `pat`; `invert` (`:g!` / `:v`) targets the *non*-matching
    /// lines. The range defaults to the whole file. The whole `:g` is one undo
    /// step, and a nested `:g`/`:v` in `cmd` fails loud (`E147`).
    fn ex_global(&mut self, range: ExRange, invert: bool, args: &str) {
        if self.in_global {
            self.echo("E147: Cannot do :global recursive");
            return;
        }
        let spec = args.trim();
        let delim = match spec.chars().next() {
            Some(d) if !d.is_alphanumeric() && d != '\\' && d != '"' => d,
            Some(_) => {
                self.echo("E146: Regular expressions can't be delimited by letters");
                return;
            }
            None => {
                self.echo("E471: Argument required");
                return;
            }
        };
        let (pat, cmd) = split_global(&spec[delim.len_utf8()..], delim);

        // An empty pattern reuses the last search/substitute pattern (like `:s`).
        let pattern = if pat.is_empty() {
            match self.last_search.as_ref() {
                Some((p, _, _)) => p.clone(),
                None => {
                    self.echo("E35: No previous regular expression");
                    return;
                }
            }
        } else {
            pat
        };
        let re = match SearchRegex::compile(
            &pattern,
            self.search_ignorecase(&pattern),
            self.search_engine(),
        ) {
            Ok(re) => re,
            Err(e) => {
                self.echo(e);
                return;
            }
        };
        let (lo, hi) = if range.explicit {
            (range.lo, range.hi)
        } else {
            (0, self.last_line())
        };

        // First pass: mark the target lines. Doing this up front means edits in
        // the command pass can't disturb which lines were selected (vim's
        // mark-then-execute). `:g` keeps the matching lines, `:g!`/`:v` the rest.
        let targets: Vec<usize> = (lo..=hi)
            .filter(|&l| re.find_from(&self.buffer().line(l), 0).is_some() != invert)
            .collect();
        self.set_substitute_search(pattern.clone());
        if targets.is_empty() {
            // `:g` with no match is a not-found, reported like `:s` (fail-loud).
            // `:v` finding "no non-matching lines" isn't a miss, so it's silent.
            if !invert {
                self.echo(format!("E486: Pattern not found: {pattern}"));
            }
            return;
        }
        let cmd = if cmd.trim().is_empty() {
            "p".to_string() // vim's default command is `:print`
        } else {
            cmd
        };

        // One undo step for the whole `:g`: force a fresh snapshot, then suppress
        // the per-command snapshots while the batch runs; leave `snapshot_taken`
        // cleared so the next edit snapshots on its own.
        self.snapshot_taken = false;
        self.push_undo();
        self.snapshot_taken = true;
        self.undo_batch_depth += 1;
        self.in_global = true;
        // `'report'`: the per-line commands run silent (`in_global` gates
        // `report_line_delta`) and the whole run reports its total below — vim's
        // rule, so `:g/x/d` says `7 fewer lines` once instead of seven times.
        let lines_before_run = self.buffer().line_count();
        // Second pass: run `cmd` on each target. The targets are marks that ride
        // every edit a command makes (a later target moves with its text; one whose
        // line a command deleted is skipped), read off the same edit journal the
        // jumplists follow. Drain it first so it holds only this run's edits.
        let id = self.cur_buffer();
        self.adjust_jumplists_for_buffer(id);
        let mut marks = GlobalTargets::new(targets);
        for i in 0..marks.len() {
            let Some(line) = marks.row(i) else {
                continue;
            };
            if line > self.last_line() {
                continue;
            }
            self.cursor.line = line;
            self.cursor.col = 0;
            self.execute_ex(&cmd);
            for edit in self.adjust_jumplists_for_buffer(id) {
                marks.shift(
                    i + 1,
                    edit.start_point,
                    edit.old_end_point,
                    edit.new_end_point,
                );
            }
        }
        self.in_global = false;
        self.undo_batch_depth -= 1;
        self.snapshot_taken = false;
        self.buffer_mut().normalize();
        self.clamp_cursor();
        // Only when the run left no message of its own: a `:g/x/s/…` already
        // reported its substitutions, and vim doesn't overwrite that with the line
        // count.
        if self.message.is_empty() {
            self.report_line_delta(lines_before_run);
        }
    }

    /// `:[range]normal[!] {keys}` — execute `keys` as if typed in Normal mode.
    /// `keys` is fed straight through [`Editor::input`] (the same recursive replay
    /// path `.`/dot-repeat uses), so the whole built-in command grammar — counts,
    /// operators, registers, insert mode — re-parses and runs synchronously.
    ///
    /// With a range, the keys run once per line, the cursor parked at column 0 of
    /// each, as a single undo step — mirroring [`Editor::ex_global`]'s command pass
    /// (a running `offset` keeps the remaining lines aligned across edits).
    ///
    /// NOTE on the bang: user keymaps live one layer up (the server's matcher), so
    /// neither `:normal` nor `:normal!` expands them here — both behave as vim's
    /// `:normal!` (built-in commands only). The flag is accepted for compatibility.
    fn ex_normal(&mut self, range: ExRange, _bang: bool, arg: &str) {
        let keys = normal_keys(arg);
        if keys.is_empty() {
            self.echo("E471: Argument required");
            return;
        }
        // Bound nesting so a `:normal` whose keys run another `:normal` (only
        // reachable with an embedded control byte via `:execute`) can't overflow
        // the stack.
        const MAX_DEPTH: usize = 200;
        if self.normal_depth >= MAX_DEPTH {
            self.echo("E192: Recursive use of :normal too deep".to_string());
            return;
        }
        // `:normal` runs its keys from Normal mode, as vim does, even when it is
        // called from Insert (an Insert mapping's `<Cmd>`, a plugin, a modeless
        // session resting in Insert). The typing step closes first, as for
        // `i_CTRL-O`, and Insert resumes afterwards if the keys finished back at a
        // clean Normal.
        let resume = self.mode.is_insert().then_some(self.mode);
        if resume.is_some() {
            self.end_typing_step();
            self.owe_typing_step();
            self.end_snippet();
            self.close_completion();
            self.mode = Mode::Normal;
        }
        self.normal_depth += 1;
        let entry = self.mode;

        if range.explicit {
            // One undo step for the whole range run (the `:global` grouping): force
            // a fresh snapshot, then suppress the per-command snapshots the fed
            // keys would otherwise take.
            self.snapshot_taken = false;
            self.push_undo();
            self.snapshot_taken = true;
            self.undo_batch_depth += 1;
            let mut offset: i64 = 0;
            for t in range.lo..=range.hi {
                let line = t as i64 + offset;
                if line < 0 || line > self.last_line() as i64 {
                    continue;
                }
                let before = self.buffer().line_count() as i64;
                self.cursor.line = line as usize;
                self.cursor.col = 0;
                for &key in &keys {
                    self.input(key);
                }
                self.abort_incomplete_normal(entry);
                offset += self.buffer().line_count() as i64 - before;
            }
            self.undo_batch_depth -= 1;
            self.snapshot_taken = false;
            self.buffer_mut().normalize();
            self.clamp_cursor();
        } else {
            for &key in &keys {
                self.input(key);
            }
            self.abort_incomplete_normal(entry);
        }

        self.normal_depth -= 1;
        if let Some(mode) = resume {
            if self.mode == Mode::Normal && self.pending.is_clean() {
                // Keys that left Insert themselves closed its undo snapshot; the
                // resumed session needs one of its own.
                if !self.snapshot_taken {
                    self.push_undo();
                    self.snapshot_taken = true;
                }
                self.mode = mode;
                self.clamp_cursor();
            }
        }
    }

    /// End `:normal`'s keys the way vim does when they run out mid-command: as if
    /// `<Esc>` were typed. An Insert/Replace the keys began is finished, a
    /// half-typed command line is cancelled, and a pending operator/count is
    /// dropped. A Visual selection is left alone (vim keeps it: nothing is
    /// waiting for a key there). Only what the keys opened is closed: a command
    /// line already open when `:normal` ran (`entry`) is the user's, not ours.
    fn abort_incomplete_normal(&mut self, entry: Mode) {
        match self.mode {
            Mode::Insert | Mode::Replace => self.handle_insert(Key::new(KeyCode::Esc)),
            Mode::Command if entry != Mode::Command => self.cancel_cmdline(),
            _ => {}
        }
        if !self.pending.is_clean() {
            self.reset_pending();
        }
    }

    /// `:[range]d[elete]` — delete the range's lines (default: the current line),
    /// landing the cursor on the line that takes their place (first non-blank).
    /// `:[range]d[elete] [x] [count]`: delete the range's lines into register `x`
    /// (the unnamed register and the `"1` ring when none is given), as `dd` would.
    /// With `[count]`, delete that many lines starting at the range's last line.
    fn ex_delete(&mut self, range: ExRange, args: &str) {
        let (reg, count) = match parse_register_and_count(args) {
            Ok(v) => v,
            Err(msg) => {
                self.echo(msg);
                return;
            }
        };
        if reg.is_some_and(super::command::is_readonly_register) {
            self.echo("E354: Invalid register name".to_string());
            return;
        }
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let range = match count {
            Some(n) => ExRange {
                lo: range.hi,
                hi: (range.hi + n - 1).min(self.last_line()),
                explicit: true,
            },
            None => range,
        };
        let before = self.buffer().line_count();
        self.push_undo();
        let (text, span) = self.linewise_span(range);
        if super::command::is_clipboard_register(reg) {
            self.clipboard_write(text, RegKind::Line);
        } else {
            self.registers
                .record_delete(reg, text, RegKind::Line, false);
        }
        self.buffer_mut().remove(span);
        self.buffer_mut().normalize();
        self.cursor.line = range.lo.min(self.last_line());
        self.cursor.col = self.first_non_blank(self.cursor.line);
        self.clamp_cursor();
        self.report_line_delta(before);
    }

    /// Parse the destination address of `:move` / `:copy` — the whole argument,
    /// which must be exactly one address (`3`, `$`, `.`, `'>+1`, `-2`, …) and
    /// nothing else. Returned 0-based and *signed*: unlike a range address, vim
    /// lets a destination be line `0`, "above the first line", which lands here
    /// as `-1`. Fails loud on a missing (*E14*) or trailing-junk (*E488*)
    /// argument rather than guessing a destination.
    fn parse_ex_dest(&self, args: &str) -> Result<i64, String> {
        let arg = args.trim();
        if arg.is_empty() {
            return Err("E14: Invalid address".to_string());
        }
        let mut i = 0;
        let dest = self.parse_ex_address_raw(arg, &mut i, self.cursor.line)?;
        if arg[i..].trim().is_empty() {
            // `0` is the only address below the first line; anything further
            // down (`:m -5` from line 1) just pins there, as vim does.
            dest.map(|line| line.clamp(-1, self.last_line() as i64))
                .ok_or_else(|| "E14: Invalid address".to_string())
        } else {
            Err("E488: Trailing characters".to_string())
        }
    }

    /// The byte span the range's lines occupy, including their newlines: up to the
    /// start of the line after the range — or the buffer end when the range runs
    /// to the last line, so the block's final newline goes too. The span
    /// `:delete` removes and [`Self::linewise_span`] copies.
    fn linewise_byte_span(&self, range: ExRange) -> std::ops::Range<usize> {
        let start = self.buffer().line_start(range.lo);
        let end = if range.hi < self.last_line() {
            self.buffer().line_start(range.hi + 1)
        } else {
            self.buffer().len_bytes()
        };
        start..end
    }

    /// The range's lines as one linewise chunk (always newline-terminated, since
    /// the rope keeps a trailing `\n`), plus the byte span they occupy.
    fn linewise_span(&self, range: ExRange) -> (String, std::ops::Range<usize>) {
        let span = self.linewise_byte_span(range);
        (self.buffer().text.slice(span.clone()).to_string(), span)
    }

    /// Splice `chunk` (a whole number of lines) in below the 0-based line `dest`,
    /// where `dest == -1` means "above the first line", and land the cursor on
    /// the last spliced line at its first non-blank — the shared tail of
    /// [`Self::ex_move`] and [`Self::ex_copy`]. Returns the line the chunk's
    /// first line landed on.
    fn splice_lines_below(&mut self, dest: i64, chunk: &str) -> usize {
        let at_line = (dest + 1).max(0) as usize;
        let at = self
            .buffer()
            .line_start(at_line.min(self.buffer().line_count()));
        self.buffer_mut().insert(at, chunk);
        self.buffer_mut().normalize();
        self.buffer_mut().modified = true;
        self.cursor.line = (at_line + chunk.matches('\n').count()).saturating_sub(1);
        self.cursor.line = self.cursor.line.min(self.last_line());
        self.cursor.col = self.first_non_blank(self.cursor.line);
        self.clamp_cursor();
        at_line
    }

    /// `:[range]m[ove] {addr}` — move the range's lines (default: the current
    /// line) to just below `addr`; `:m0` lifts them to the top of the buffer.
    /// The cursor lands on the last moved line. Moving a range into itself is
    /// *E134*, as in vim.
    fn ex_move(&mut self, range: ExRange, args: &str) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let dest = match self.parse_ex_dest(args) {
            Ok(dest) => dest,
            Err(e) => return self.echo_err(e),
        };
        // Landing strictly inside the range would be a self-overlapping splice.
        if dest >= range.lo as i64 && dest < range.hi as i64 {
            return self.echo_err("E134: Cannot move a range of lines into itself");
        }
        // Just above the range or just below its last line moves nothing (vim's
        // `do_move`): leave the buffer unmodified, cursor on the range's last line.
        if dest == range.lo as i64 - 1 || dest == range.hi as i64 {
            self.cursor.line = range.hi;
            self.cursor.col = self.first_non_blank(range.hi);
            self.clamp_cursor();
            return;
        }
        self.push_undo();
        let (chunk, span) = self.linewise_span(range);
        // Marks *inside* the moved block have to ride it to its new home (vim's
        // `mark_adjust`), or the lift below would drop them as deleted lines. This
        // is what makes the `:m '>+1<CR>gv=gv` idiom repeat: `` '< ``/`` '> ``
        // follow the block, so `gv` reselects the lines that just moved. The `.`
        // last-change mark is excluded — the splice itself is the last change.
        let carried: Vec<(char, usize, usize)> = self
            .buffer()
            .marks
            .iter()
            .filter(|(&name, &(line, _))| name != '.' && (range.lo..=range.hi).contains(&line))
            .map(|(&name, &(line, col))| (name, line - range.lo, col))
            .collect();
        for &(name, _, _) in &carried {
            self.buffer_mut().marks.remove(&name);
        }
        self.buffer_mut().remove(span);
        self.buffer_mut().normalize();
        // Lines below the lifted block shifted up by its height, so a destination
        // past the block has to shift with them.
        let lifted = (range.hi - range.lo + 1) as i64;
        let dest = if dest > range.hi as i64 {
            dest - lifted
        } else {
            dest
        };
        let landed = self.splice_lines_below(dest, &chunk);
        for (name, offset, col) in carried {
            self.buffer_mut().marks.insert(name, (landed + offset, col));
        }
    }

    /// `:[range]co[py] {addr}` (also `:t`) — copy the range's lines (default: the
    /// current line) to just below `addr`, leaving the originals in place. The
    /// cursor lands on the last copy. Unlike `:move`, copying a range into
    /// itself is legal.
    fn ex_copy(&mut self, range: ExRange, args: &str) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let dest = match self.parse_ex_dest(args) {
            Ok(dest) => dest,
            Err(e) => return self.echo_err(e),
        };
        let before = self.buffer().line_count();
        self.push_undo();
        let (chunk, _) = self.linewise_span(range);
        self.splice_lines_below(dest, &chunk);
        self.report_line_delta(before);
    }

    /// `:[line]pu[t] [x]` — insert register `x` (default the unnamed register) as
    /// whole lines below the addressed line (default the current line), or above
    /// it with `:put!`. Always linewise: a charwise register's text is inserted as
    /// a line regardless of its own kind, matching vim's `:put`. An empty register
    /// reports `E353` rather than silently doing nothing.
    fn ex_put(&mut self, range: ExRange, args: &str, above: bool) {
        if !self.modifiable() {
            self.refuse_edit();
            return;
        }
        let arg = args.trim();
        let reg = arg.chars().next();
        // `:put ={expr}`: evaluate the expression now and put its value (vim's form),
        // storing it in `"=` as the expression register does. A bare `:put =` puts the
        // stored value.
        if let Some(src) = arg.strip_prefix('=').filter(|s| !s.trim().is_empty()) {
            match self.eval_expr_register(src) {
                Ok(text) => {
                    let kind = if text.ends_with('\n') {
                        RegKind::Line
                    } else {
                        RegKind::Char
                    };
                    self.registers.set_api('=', text, kind, false);
                }
                Err(err) => {
                    self.echo(format!("E:{err}"));
                    return;
                }
            }
        }
        let text = match self.register_text(reg) {
            Ok(Some((text, _))) if !text.is_empty() => text,
            // The clipboard couldn't be read and has said why; an E353 would hide it.
            Err(_) => return,
            _ => {
                self.echo(format!("E353: Nothing in register {}", reg.unwrap_or('"')));
                return;
            }
        };
        let before = self.buffer().line_count();
        self.push_undo();
        // Force linewise: ensure the chunk is a whole number of lines so the
        // insert can't splice into an existing line.
        let mut chunk = text;
        if !chunk.ends_with('\n') {
            chunk.push('\n');
        }
        let line = range.hi.min(self.last_line());
        let at = if above {
            self.buffer().line_start(line)
        } else {
            self.buffer()
                .line_start((line + 1).min(self.buffer().line_count()))
        };
        self.buffer_mut().insert(at, &chunk);
        self.buffer_mut().normalize();
        self.buffer_mut().modified = true;
        // Cursor lands on the last inserted line, at its first non-blank (vim).
        let inserted = chunk.matches('\n').count();
        self.cursor.line = if above {
            line + inserted - 1
        } else {
            line + inserted
        };
        self.cursor.col = self.first_non_blank(self.cursor.line);
        self.clamp_cursor();
        self.report_line_delta(before);
    }

    /// `:[range]p[rint]` — echo the range's lines (default: the current line). The
    /// message line shows the last; each is recorded in `:messages`. Also the
    /// default command for a bare `:g/pat/`.
    fn ex_print(&mut self, range: ExRange) {
        for l in range.lo..=range.hi.min(self.last_line()) {
            let line = self.buffer().line(l);
            self.echo(line);
        }
    }

    /// Open a `:s///c` confirm substitute over `[lo, hi]`: light up the pattern
    /// highlight (matches show while prompting), seed the walk, and prompt on the
    /// first match — or finish straight away if the range holds none. The
    /// substitute is *not* recorded for repeats here; the caller in
    /// [`Self::run_substitute`] already did that before this point.
    fn begin_subst_confirm(
        &mut self,
        re: SearchRegex,
        rep: String,
        global: bool,
        pattern: String,
        lo: usize,
        hi: usize,
    ) {
        self.set_substitute_search(pattern);
        self.subst_confirm = Some(SubstConfirm {
            re,
            rep,
            global,
            hi,
            line: lo,
            byte: 0,
            cur: None,
            line_dirty: false,
            no_empty_at: None,
            subs: 0,
            nlines: 0,
            last_changed: None,
            pushed: false,
        });
        self.subst_confirm_seek();
    }

    /// Find the next match from the walk's current position and prompt for it,
    /// putting the cursor on the match and the `replace with …?` question on the
    /// message line. Skips lines with no match; finishes when the range is spent.
    fn subst_confirm_seek(&mut self) {
        loop {
            let (line, byte, hi) = {
                let sc = self.subst_confirm.as_ref().expect("confirm active");
                (sc.line, sc.byte, sc.hi)
            };
            if line > hi {
                self.subst_confirm_finish();
                return;
            }
            let text = self.buffer().line(line);
            // Compile a `\=` replacement per seek — microseconds, and a handful of
            // seeks per confirm walk, so it is not worth caching on the state.
            let rep = {
                let sc = self.subst_confirm.as_ref().expect("confirm active");
                sc.rep.clone()
            };
            let handle = match subst_expr_src(&rep) {
                Some(src) => match self.sandbox_compile(src, &["m", "lnum"]) {
                    Ok(h) => Some(h),
                    Err(err) => {
                        self.echo(format!("E1300: {err}"));
                        self.subst_confirm_finish();
                        return;
                    }
                },
                None => None,
            };
            let found = self.with_sandbox(|ed, sb| {
                let mut call = |groups: &[Option<&str>]| match sb.as_mut() {
                    Some(engine) => engine.call_subst(
                        handle.expect("a handle exists whenever the expression form is used"),
                        groups,
                        line + 1,
                    ),
                    None => Err(SandboxError::Unavailable),
                };
                let mut repl_src = match handle {
                    Some(_) => Repl::Expr(&mut call),
                    None => Repl::Template(&rep),
                };
                let sc = ed.subst_confirm.as_ref().expect("confirm active");
                sc.re.match_replacement(&text, byte, &mut repl_src)
            });
            if let Some(h) = handle {
                self.sandbox_release(h);
            }
            let found = match found {
                Ok(v) => v,
                Err(err) => {
                    self.echo(format!("E1300: {err}"));
                    self.subst_confirm_finish();
                    return;
                }
            };
            match found {
                Some((s, e, _))
                    if s == e
                        && self
                            .subst_confirm
                            .as_ref()
                            .expect("confirm active")
                            .no_empty_at
                            == Some(s) =>
                {
                    let nb = next_char_boundary(&text, s);
                    let sc = self.subst_confirm.as_mut().expect("confirm active");
                    sc.no_empty_at = None;
                    if nb == s {
                        sc.line += 1;
                        sc.byte = 0;
                        sc.line_dirty = false;
                    } else {
                        sc.byte = nb;
                    }
                }
                Some((s, e, repl)) => {
                    self.subst_confirm.as_mut().expect("confirm active").cur =
                        Some((s, e, repl.clone()));
                    self.cursor.line = line;
                    self.cursor.col = s;
                    self.clamp_cursor();
                    self.ensure_visible();
                    // Show the diff on the match being prompted, exactly like the
                    // typed-line preview: strike the matched text and splice the
                    // replacement in after it. Repopulated each seek, so it always
                    // tracks the current match; the plain match highlight is dropped
                    // from this one span (see `subst_confirm_current`).
                    let line_start = self.buffer().line_start(line);
                    self.clear_subst_preview();
                    self.set_subst_preview_marks(line_start + s, line_start + e, &repl);
                    // Set the prompt directly, not via `echo`: it's a transient
                    // question, kept off the `:messages` history (like vim).
                    self.message_error = false;
                    self.message = format!("replace with {repl} (y/n/a/l/q/^E/^Y)?");
                    return;
                }
                None => {
                    // No (more) matches on this line — drop to the next.
                    let sc = self.subst_confirm.as_mut().expect("confirm active");
                    sc.line += 1;
                    sc.byte = 0;
                    sc.line_dirty = false;
                    sc.no_empty_at = None;
                }
            }
        }
    }

    /// Answer the open confirm prompt. `y` substitutes and advances, `n` skips,
    /// `a` substitutes this match and every remaining one without prompting, `l`
    /// substitutes this one then stops, `q`/`<Esc>` stop without it. Any other
    /// key leaves the prompt up (vim beeps).
    pub(crate) fn subst_confirm_key(&mut self, key: Key) {
        let Some((s, e, repl)) = self.subst_confirm.as_ref().and_then(|sc| sc.cur.clone()) else {
            // No pending match (defensive) — close the walk out.
            self.subst_confirm_finish();
            return;
        };
        // `^E`/`^Y` scroll the window one line to peek around the match, leaving
        // the prompt up and the match unconsumed (vim). The pending match lives in
        // `cur`, not the cursor, so a peek that rides the cursor along is harmless —
        // and required here, because bemtvi re-runs `ensure_visible` every redraw
        // and would otherwise snap the view straight back to the on-match cursor.
        // So use the full cursor-pulling [`scroll_line`], and clear `scroll_from`
        // so the early return doesn't leak a stale scroll gesture.
        if key.ctrl && matches!(key.code, KeyCode::Char('e') | KeyCode::Char('y')) {
            self.scroll_line(key.code == KeyCode::Char('e'), 1);
            self.scroll_from = None;
            return;
        }
        let answer = match key.code {
            KeyCode::Esc => 'q',
            KeyCode::Char(c) if !key.ctrl => c,
            _ => return, // ignore; keep the prompt up
        };
        match answer {
            'y' => {
                self.subst_confirm_apply(s, e, &repl);
                self.subst_confirm_seek();
            }
            'n' => {
                self.subst_confirm_skip(s, e);
                self.subst_confirm_seek();
            }
            'l' => {
                self.subst_confirm_apply(s, e, &repl);
                self.subst_confirm_finish();
            }
            'a' => {
                // This match and all the rest, no further prompts.
                self.subst_confirm_apply(s, e, &repl);
                while let Some((s, e, repl)) = {
                    self.subst_confirm_seek();
                    self.subst_confirm.as_ref().and_then(|sc| sc.cur.clone())
                } {
                    self.subst_confirm_apply(s, e, &repl);
                }
            }
            'q' => self.subst_confirm_finish(),
            _ => {} // unknown answer: leave the prompt up
        }
    }

    /// Substitute the match at `[s, e)` on the walk's current line with `repl`,
    /// tallying it and setting the continuation point. A `\r`-splitting `repl`
    /// pushes later lines down, so `hi` and the continuation line shift by the
    /// number of newlines introduced.
    fn subst_confirm_apply(&mut self, s: usize, e: usize, repl: &str) {
        let (line, global) = {
            let sc = self.subst_confirm.as_ref().expect("confirm active");
            (sc.line, sc.global)
        };
        if !self.subst_confirm.as_ref().expect("confirm active").pushed {
            self.push_undo();
            self.subst_confirm.as_mut().expect("confirm active").pushed = true;
        }
        let start = self.buffer().line_start(line);
        self.buffer_mut().remove(start + s..start + e);
        self.buffer_mut().insert(start + s, repl);

        let extra = repl.matches('\n').count();
        // Where the rest of the original line now begins: just past `repl`, on a
        // later rope line when `repl` split it.
        let tail_byte = match repl.rfind('\n') {
            Some(nl) => repl.len() - (nl + 1),
            None => s + repl.len(),
        };
        let cont_line = line + extra;
        // An empty match (`s == e`) would re-fire at the same spot forever; step
        // one char on so the walk progresses (mirrors the regex crate's
        // empty-match handling). `None` when there is no char left to step onto —
        // the EOL empty match (e.g. `:s/$/X/gc`), where the next line must
        // continue the walk instead of re-prompting the same spot indefinitely.
        let cont_byte = if global && e == s && extra == 0 {
            let nb = next_char_boundary(&self.buffer().line(cont_line), tail_byte);
            (nb != tail_byte).then_some(nb)
        } else {
            Some(tail_byte)
        };

        let sc = self.subst_confirm.as_mut().expect("confirm active");
        sc.subs += 1;
        if !sc.line_dirty {
            sc.nlines += 1;
            sc.line_dirty = true;
        }
        sc.hi += extra;
        sc.last_changed = Some(cont_line);
        if global {
            match cont_byte {
                // The rest of the original line continues on `cont_line` (pushed
                // down by any `\r` split), still the same line for the count.
                Some(b) => {
                    sc.line = cont_line;
                    sc.byte = b;
                    sc.no_empty_at = (e > s).then_some(b);
                }
                None => {
                    sc.line = cont_line + 1;
                    sc.byte = 0;
                    sc.line_dirty = false;
                    sc.no_empty_at = None;
                }
            }
        } else {
            // One substitution per line without `g`: move to the next line.
            sc.line = cont_line + 1;
            sc.byte = 0;
            sc.line_dirty = false;
            sc.no_empty_at = None;
        }
    }

    /// Decline the match ending at `e` and advance the walk past it (to the next
    /// line without `g`, else just past this match on the same line).
    fn subst_confirm_skip(&mut self, s: usize, e: usize) {
        let (line, global) = {
            let sc = self.subst_confirm.as_ref().expect("confirm active");
            (sc.line, sc.global)
        };
        if global {
            // Resume just past the match. The step is measured from the match's
            // OWN end, never from the walk's search start (`sc.byte`) — that start
            // sits before the match, so `e` is always "past" it and an empty match
            // would be re-found at `e`, re-prompting the same spot forever.
            //
            // An empty match (`s == e`) therefore needs a real one-char step, and
            // `None` when there is no char left to step onto — the EOL empty match
            // (`:s/$/X/gc`), where the walk must continue on the next line.
            let next = if e > s {
                Some(e)
            } else {
                let nb = next_char_boundary(&self.buffer().line(line), e);
                (nb != e).then_some(nb)
            };
            let sc = self.subst_confirm.as_mut().expect("confirm active");
            match next {
                Some(b) => {
                    sc.byte = b;
                    sc.no_empty_at = (e > s).then_some(b);
                }
                None => {
                    sc.line += 1;
                    sc.byte = 0;
                    sc.line_dirty = false;
                    sc.no_empty_at = None;
                }
            }
        } else {
            let sc = self.subst_confirm.as_mut().expect("confirm active");
            sc.line += 1;
            sc.byte = 0;
            sc.line_dirty = false;
            sc.no_empty_at = None;
        }
    }

    /// Close out the confirm walk: normalize and land the cursor on the last
    /// changed line (vim's resting place), then report the count — silent for a
    /// lone single substitution, just like the non-confirm path.
    fn subst_confirm_finish(&mut self) {
        // Drop the current-match diff overlay before the walk ends.
        self.clear_subst_preview();
        let sc = self.subst_confirm.take().expect("confirm active");
        if let Some(last) = sc.last_changed {
            self.buffer_mut().normalize();
            self.cursor.line = last;
            self.cursor.col = self.first_non_blank(last);
            self.clamp_cursor();
        }
        // Clear the now-stale prompt; report a count only when there's more than
        // one substitution or more than one line (vim stays silent otherwise).
        self.message.clear();
        if sc.subs != 0 && (sc.subs != 1 || sc.nlines != 1) {
            self.echo(fmt_subst_report(
                sc.subs,
                "substitution",
                "substitutions",
                sc.nlines,
            ));
        }
    }

    /// `:w` (and the write half of `:wq` / `:x`, which pass `then_quit`). In a daemon
    /// session (off-tick save mode) this *snapshots and enqueues* the write instead of
    /// touching the filesystem — the server pushes the bytes over the wire and
    /// finalizes the saved-state on the ack — so a slow remote write never freezes the
    /// editor; otherwise it writes synchronously through `host_fs` exactly as before.
    fn ex_write(&mut self, args: &str, bang: bool, then_quit: Option<bool>) {
        let mut path = if args.is_empty() {
            None
        } else {
            Some(PathBuf::from(args))
        };
        // Locked to one file: it's written to that file and nowhere else (a write to
        // another name would also rename the buffer to it).
        if let Some(locked) = self.locked_buffer() {
            if let Some(named) = &path {
                if self.refuse_other_file(named) {
                    return;
                }
                // Only the file's own buffer goes to it: another written there would
                // clobber it and take its name.
                if self.cur_buffer() != locked {
                    self.echo_locked(locked);
                    return;
                }
                // The name matched the file lexically, which isn't where the OS writes
                // when a `..` follows a symlink (`link/../file`): write the buffer's own
                // path, the one it was opened by.
                path = None;
            }
        }
        // Off-tick save (daemon session): the disk-change guard can't run here — it
        // needs a remote stat we've sworn off the tick (a `HostWatch`-driven check is a
        // later slice) — so we only reject a path-less write up front. The actual
        // snapshot + enqueue happens in `commit_pre_write`, after `BufWritePre`.
        if self.host_fs_offtick {
            if path.is_none() && self.buffer().path.is_none() {
                self.echo("E32: No file name");
                return;
            }
            // The stat is off the tick, but the remote watch may already have reported
            // the file changed — then refuse exactly as the local guard below does.
            let writes_own_file = match &path {
                None => true,
                Some(p) => self.buffer().path.as_deref() == Some(p.as_path()),
            };
            if !bang && writes_own_file && self.buffer().disk_drifted() {
                self.echo(
                    "WARNING: The file has changed on disk since editing started (add ! to override)",
                );
                return;
            }
        } else {
            // Refuse to overwrite a file that changed on disk since we read or last
            // saved it, unless forced with `:w!`. The guard only applies to a write to
            // the buffer's *own* file — `:w other-name` targets a different file the
            // buffer's disk snapshot says nothing about (that's E13 territory, not
            // handled here). `:w!` skips the check and clobbers, as in vim. A refused
            // write records no intent, so it fires no `BufWritePre`/`BufWritePost`.
            let writes_own_file = match &path {
                None => true,
                Some(p) => self.buffer().path.as_deref() == Some(p.as_path()),
            };
            let fs = self.host_fs.clone();
            if !bang && writes_own_file && self.buffer().disk_changed(&*fs) {
                self.echo(
                    "WARNING: The file has changed on disk since editing started (add ! to override)",
                );
                return;
            }
        }
        // Record the write instead of performing it: the server fires (and awaits)
        // `BufWritePre`, then commits via `commit_pre_write` — so a handler's buffer
        // mutation (format / trim-on-save) is what gets serialized. `then_quit` rides
        // the intent so `:wq` / `:x` closes the window only after the write lands.
        let buffer = self.cur_buffer();
        let seq = self.next_write_seq();
        self.pending_pre_writes.push(PreWrite {
            seq,
            buffer,
            path,
            then_quit,
            report: true,
            range: None,
            force: bang,
        });
    }

    /// `:[range]w[rite][!] [file]`. A range that covers the whole buffer is a plain
    /// write. Any other range writes just those lines (vim's partial write): to another
    /// file freely, over the buffer's own file only with `!` (*E140*). The buffer keeps
    /// its name and `modified` state either way.
    fn ex_write_range(&mut self, args: &str, bang: bool, range: ExRange) {
        let whole = range.lo == 0 && range.hi >= self.last_line();
        if !range.explicit || whole {
            self.ex_write(args, bang, None);
            return;
        }
        let path = (!args.is_empty()).then(|| PathBuf::from(args));
        let own_file = match &path {
            None => true,
            Some(p) => self.buffer().path.as_deref() == Some(p.as_path()),
        };
        if own_file && !bang {
            self.echo("E140: Use ! to write partial buffer");
            return;
        }
        if let Some(named) = &path {
            if self.locked_buffer().is_some() && self.refuse_other_file(named) {
                return;
            }
        }
        let buffer = self.cur_buffer();
        let seq = self.next_write_seq();
        self.pending_pre_writes.push(PreWrite {
            seq,
            buffer,
            path,
            then_quit: None,
            report: true,
            range: Some((range.lo, range.hi)),
            force: bang,
        });
    }

    /// `:q` / `<C-w>q` — close the focused window. Closing a float, or an ordinary
    /// window while other ordinary windows remain, is exactly `<C-w>c`: the window
    /// goes away and its buffer stays in the store (other windows may still show
    /// it, or it's reachable via `:b`), so there is nothing to lose and no modified
    /// guard — closing a non-last window onto a modified buffer is fine. Only the
    /// **last ordinary** window is a real editor quit, which defers to
    /// [`Self::ex_quit_all`] (and its `E37` guard); a leftover float never keeps
    /// the editor alive (and gating on the *total* window count would wrongly try
    /// to close that last ordinary window, stranding focus on a deleted id).
    pub(crate) fn ex_quit(&mut self, bang: bool) {
        // `:q` on a focused float closes just the float and never quits the
        // editor. For a tiled window, only the *last tiled* one is a real quit —
        // floats don't keep the editor alive, nor do they count toward "more
        // than one window" (the last-tiled rule lives in `remove_window`).
        let on_float = self.windows.cur().float.is_some();
        if on_float || self.windows.tiled_count() > 1 {
            self.close_window();
            return;
        }
        // Last tiled window of *this* tab. What that means depends on the focused
        // layer (`self.windows` only ever holds the focused layer's tree):
        match self.focused_layer {
            // A dock: `:q` is a dock dismissal, never an editor quit — the main
            // layer's buffers are still open. Route through `close_tab`, whose
            // last-tab guard closes the whole dock; an earlier dock tab just closes.
            Layer::Dock(_) => self.close_tab(),
            // Main layer: another tab open means `:q` closes the tab page (like
            // `:tabclose`) — its buffers stay loaded, so there's nothing to lose and
            // no modified guard, same as a non-last window. The genuine last window
            // of the last tab is a real editor quit.
            Layer::Main => {
                if self.main_tabs.tabs.len() > 1 {
                    self.close_tab();
                } else {
                    self.ex_quit_all(bang);
                }
            }
        }
    }

    /// `:qa` (and last-window `:q`) — quit the *editor*, but only if nothing
    /// would be lost. With `!`, exit unconditionally (discarding every buffer).
    /// Otherwise, if any buffer has unsaved changes, *don't* quit: surface that
    /// buffer (the current one if it's the one modified, else the lowest-numbered
    /// modified buffer) **in its own layer** — crossing into its home dock when it
    /// lives in one, never dragging it into the main area — and report `E37`, so the
    /// user sees what's blocking the quit. With no modified buffers, exit.
    fn ex_quit_all(&mut self, bang: bool) {
        if bang {
            self.request_exit();
            return;
        }
        let cur = self.current_buffer_id();
        if self.buffer().modified && !self.quit_safe_unnamed(cur) {
            // Already showing the offending buffer.
            self.echo("E37: No write since last change (add ! to override)");
            return;
        }
        match self.first_blocking_modified_buffer() {
            Some(id) => {
                // Surface the blocking buffer *in its own layer* — buffers are
                // scoped per layer, so a dock's modified buffer must reappear in
                // that dock, never get yanked into the main area (which would hide
                // the real main buffer and retag the dock buffer's home layer).
                // Cross to its home layer first when it's still open, then show it.
                let home = self.buffers.get(id).layer;
                if home != self.focused_layer && self.layer_is_open(home) {
                    self.switch_layer(home);
                }
                // Warn after the switch — the layer/buffer change clears the message.
                self.switch_buffer(id);
                self.echo(format!(
                    "E37: No write since last change for buffer {} (add ! to override)",
                    id.0
                ));
            }
            None => self.request_exit(),
        }
    }

    /// Commit the *intent* to quit the editor: the gated exit sequence
    /// (`QuitPre`/`ExitPre`/`VimLeavePre` → `VimLeave` → [`should_quit`](Self::should_quit))
    /// is driven server-side, since the core can't re-enter Lua to fire the events. The
    /// `E37` guard has already passed by the time this is called (or `!` bypassed it), so
    /// this is the point of no return — a handler can flush/clean up asynchronously, but
    /// can't cancel. See [`take_exit_requested`](Self::take_exit_requested).
    fn request_exit(&mut self) {
        self.exit_requested = true;
    }

    /// Take the pending editor-exit intent (`true` once, then cleared) — the server's
    /// signal to begin the gated exit sequence. Distinct from [`should_quit`](Self::should_quit),
    /// which the server sets only *after* the sequence's handlers have all settled.
    pub fn take_exit_requested(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }

    /// Whether an editor-exit intent is pending (a non-consuming peek at
    /// [`take_exit_requested`](Self::take_exit_requested)). The server's `run_pending` keeps
    /// its fixpoint alive on this so a `:qa` that lands *inside* the loop (a deferred command,
    /// a `:wqa` replay) gets a further round to begin the exit sequence rather than the loop
    /// breaking with the intent still unconsumed.
    pub fn has_exit_requested(&self) -> bool {
        self.exit_requested
    }

    /// The lowest-numbered buffer whose unsaved changes would actually be **lost** on
    /// quit — modified, and not a [`quit_safe_unnamed`](Self::quit_safe_unnamed) buffer
    /// the workspace session is about to persist. `None` when nothing blocks the quit.
    fn first_blocking_modified_buffer(&self) -> Option<BufferId> {
        self.buffers
            .map
            .iter()
            .filter(|(_, ob)| ob.buffer.modified)
            .map(|(id, _)| *id)
            .find(|id| !self.quit_safe_unnamed(*id))
    }

    /// Whether buffer `id`'s unsaved changes will be **persisted** by the workspace
    /// session on exit, so `:qa` needn't block (`E37`) on it: a modified, ordinary,
    /// **unnamed** (`[No Name]`) buffer that is shown in a window the session captures —
    /// any main tab *or* any edge dock (see [`Self::buffer_in_persisted_window`]) — with
    /// `'workspacepersistunnamed'` on in a layout-capturing session. A *hidden* modified
    /// `[No Name]` isn't captured, so it still blocks — its content really would be lost.
    fn quit_safe_unnamed(&self, id: BufferId) -> bool {
        if !self.options.workspace_persist_unnamed || !self.session_captures_layout {
            return false;
        }
        let Some(ob) = self.buffers.map.get(&id) else {
            return false;
        };
        ob.buffer.path.is_none() && !ob.buffer.read_only() && self.buffer_in_persisted_window(id)
    }

    /// Whether `buf` is shown in a tiled window the workspace session will CAPTURE: any
    /// main tab, or any existing edge dock (visible or hidden). Mirrors exactly the trees
    /// [`Editor::export_session`] + `export_docks` walk, so [`Self::quit_safe_unnamed`]
    /// exempts precisely the unnamed buffers the session is about to persist. Floating
    /// windows are excluded (the session never captures floats).
    ///
    /// Deliberately does NOT use [`Editor::window_showing`]: that reads `self.windows`
    /// for the active main tab, which holds the *dock* tree when a dock has focus (the
    /// main tree is parked then), so it scans the wrong tree and misses a main-layer
    /// buffer — the exact case (`:qa` from a focused dock) this guards. [`Editor::tab_tree`]
    /// resolves the active main tab correctly regardless of which layer holds focus.
    fn buffer_in_persisted_window(&self, buf: BufferId) -> bool {
        let main_trees = self.tab_ids().into_iter().filter_map(|t| self.tab_tree(t));
        let dock_trees = super::DockSide::ALL
            .into_iter()
            .filter(|&s| self.dock_exists(s))
            .filter_map(|s| self.layer_tree(super::Layer::Dock(s)));
        for tree in main_trees.chain(dock_trees) {
            for win in tree.leaves() {
                if tree.try_get(win).map(|w| w.buffer) == Some(buf) {
                    return true;
                }
            }
        }
        false
    }

    /// `btv.open(path, { where })` — open `path` (a file or directory) in the editing
    /// area. With `where_main`, first cross back to the **Main** layer so an open
    /// fired from a dock keymap (a file tree's `<CR>`) lands in the main editor
    /// rather than inside the sidebar; otherwise it opens in the current window like
    /// `:edit`. Reuses the `:edit` open dispatch wholesale (the in-window explorer
    /// for a directory, the shared open kernel for a file, off-tick aware).
    pub fn open_path_in_layer(&mut self, path: &str, where_main: bool) {
        if path.is_empty() {
            self.echo("E32: No file name");
            return;
        }
        if where_main {
            self.ensure_main_layer();
        }
        self.ex_edit(path, false);
    }

    /// `:e[dit][!] [++enc=<encoding>] [file]` — parse any leading `++opt` read options
    /// (currently just `++enc`/`++encoding`, vim's forced-encoding read option) off the
    /// front, then hand the remaining file argument to [`ex_edit_file`](Self::ex_edit_file)
    /// with the forced encoding armed for that one read.
    ///
    /// With **no filename** it re-edits the *current* file: bare `:e` reloads it from
    /// disk, `:e!` reloads discarding unsaved changes (vim's revert), and
    /// `:e ++enc=<encoding>` reloads forcing an encoding — the "I opened this and it
    /// decoded wrong" fix, instead of reordering `'fileencodings'`. Only a buffer with
    /// no name at all is an `E32`. A bogus encoding fails loud (`E474`).
    fn ex_edit(&mut self, args: &str, bang: bool) {
        let (forced_enc, file) = match parse_edit_plusplus(args) {
            Ok(parsed) => parsed,
            Err(e) => {
                self.echo(e);
                return;
            }
        };

        // An empty filename re-edits the current file, whatever the options — `:e` /
        // `:e!` (vim's reload/revert) as much as `:e ++enc=…`. `E32` is for a buffer that
        // genuinely has no name, not for the argument being absent.
        let file = if file.is_empty() {
            match self.current_file_name() {
                Some(name) => name,
                None => {
                    self.echo("E32: No file name");
                    return;
                }
            }
        } else {
            file
        };

        // Arm the override for the reads `ex_edit_file` drives (synchronous, or copied
        // onto a deferred `PendingOpen`), then clear it so no later read inherits it.
        self.forced_read_encoding = forced_enc;
        self.ex_edit_file(&file, bang);
        self.forced_read_encoding = None;
    }

    fn ex_edit_file(&mut self, args: &str, bang: bool) {
        if args.is_empty() {
            self.echo("E32: No file name");
            return;
        }
        let path = PathBuf::from(args);

        // `:e dir` opens the in-window file explorer (vim's netrw), which is a pure-Lua
        // plugin (`prelude/explorer.lua`). A directory flows through the ordinary
        // open-or-switch path below: `should_defer_open` (a `BufReadCmd` handler is
        // registered) enqueues it so the server fires `BufReadCmd` and the explorer claims
        // the read and fills the listing. The core has no directory-buffer notion, so
        // there is no directory-specific branch here.

        // Re-editing the current file reloads it in place (`:e` / `:e!`),
        // discarding unsaved changes — so the modified guard applies here.
        // cwd-aware: `:e <abs path of the current relative buffer>` reloads in
        // place too, rather than stranding a duplicate buffer.
        if self.current_buffer_is(&path) {
            // …*unless* this window was created a moment ago by a split and inherited
            // exactly this buffer — `:split <the file you are already editing>`. vim takes
            // `do_ecmd`'s old-buffer path there and reads nothing: the window already
            // shows the file, so re-reading it would discard unsaved changes (or refuse
            // with `E37`) and re-root the undo tree, on a command that only asked for a
            // second view. Consuming the inherit record is what makes the split a
            // *display* rather than a silent inherit, so `BufWinEnter` still fires for the
            // new window — which is the half of vim's behavior that is not a no-op.
            //
            // A forced `++enc` is the exception: `:split ++enc=… <current file>` asks for
            // the file to be decoded again, which is a read by definition. Short-circuiting
            // it would swallow the one thing the command was typed for.
            let cur_win = self.windows.current;
            let cur_buf = self.cur_buffer();
            let inherited = self
                .forced_read_encoding
                .is_none()
                .then(|| {
                    self.inherited_windows
                        .iter()
                        .position(|&(w, b)| w == cur_win && b == cur_buf)
                })
                .flatten();
            if let Some(i) = inherited {
                self.inherited_windows.remove(i);
                return;
            }
            if self.buffer().modified && !bang {
                self.echo("E37: No write since last change (add ! to override)");
                return;
            }
            // Off-tick (daemon session): defer the re-read to the server, which
            // fetches over the wire and replaces this buffer's content when it lands
            // (`load_str_into`). The old content shows until then — a slow remote
            // reload never freezes the editor.
            if self.host_fs_offtick {
                let buf = self.cur_buffer();
                self.enqueue_open(buf, path);
            } else {
                self.load_into_current(&path);
            }
            return;
        }

        // Otherwise open or switch into the current window through the shared open
        // kernel: switch to it if already open (the current buffer stays in the list —
        // vim's `hidden` — so no modified guard), reuse a throwaway `[No Name]` in place
        // (so the first `:e` doesn't strand an empty buffer 1), or load a fresh buffer and
        // switch. The kernel routes the load off-tick in a daemon session and synchronously
        // otherwise — the same `:tabnew` / go-to / explorer share.
        //
        // Reaching here means the target is *not* the current file (the reload
        // branch above returned), so this is a jump in vim's sense: record the
        // position we leave first, so `<C-o>` returns here after the switch. (The
        // shared `edit_in_current_window` kernel must not do this itself — the
        // located-navigation callers, e.g. `jump_to`, record their own jump.)
        self.record_jump_context();
        self.edit_in_current_window(&path);
    }

    /// `:split [file]` / `:vsplit [file]` — split the focused window, then (with a
    /// file argument) `:edit` it in the new window. With no argument both windows
    /// show the same buffer.
    fn ex_split(&mut self, dir: SplitDir, args: &str) {
        let file = args.trim();
        // Locked to one file: refuse another before splitting, so a refused `:sp other`
        // leaves no stray window behind (`:sp` itself, the same buffer, is fine).
        if !file.is_empty() && self.refuse_other_file(Path::new(file)) {
            return;
        }
        self.split(dir);
        if !file.is_empty() {
            self.ex_edit(file, false);
        }
    }

    /// `:new` / `:vnew` — split the focused window and open a fresh `[No Name]`
    /// buffer in the new window.
    /// `:new [file]` / `:vnew [file]`: split, then edit `file` in the new window, or
    /// with no file start an empty buffer there. With a file it is `:split {file}`
    /// (`:vsplit {file}`), as in vim.
    fn ex_new(&mut self, dir: SplitDir, args: &str) {
        if !args.trim().is_empty() {
            if let Some(a) = self.expand_file_arg_or_echo(args) {
                self.ex_split(dir, &a);
            }
            return;
        }
        if self.refuse_new_file_buffer() {
            return;
        }
        self.split(dir);
        self.ex_enew();
    }

    /// `:tabnew` / `:tabedit [file]` — open a new tab page after the current one.
    /// With a file argument the new tab edits it; with none it opens a fresh
    /// `[No Name]` buffer (vim's behavior for both names). The new tab inherits the
    /// source window's local options (the number gutter), like a split does.
    ///
    /// The buffer is resolved *before* the tab is created — a fresh empty one, the
    /// named file reused if already open, or a new buffer loaded from disk — so the
    /// new tab never reuses (and clobbers) the current tab's buffer the way an
    /// in-place `:edit` of a throwaway buffer would.
    fn ex_tabnew(&mut self, args: &str) {
        let options = self.windows.cur().options.clone();
        let file = args.trim();
        // Locked to one file: no other file, and no new empty one — checked up front,
        // since a failed load below falls back to an empty buffer.
        let refused = if file.is_empty() {
            self.refuse_new_file_buffer()
        } else {
            self.refuse_other_file(Path::new(file))
        };
        if refused {
            return;
        }
        let buf = if file.is_empty() {
            self.add_buffer(Buffer::empty())
        } else {
            // Share the open kernel — but a new tab must get its *own* buffer (never reuse
            // the current window's the way `:e` does), so this is `open_buffer`
            // (find-or-load), not `edit_in_current_window`. Off-tick aware via the kernel.
            // A failed synchronous load falls back to an empty buffer so the tab still opens.
            self.open_buffer(&PathBuf::from(file))
                .unwrap_or_else(|| self.add_buffer(Buffer::empty()))
        };
        self.new_tab(buf, options);
    }

    /// `:res[ize] {n}` — set the focused window's height; `:vertical resize {n}`
    /// routes here with `axis = Vertical` for its width. `{n}` is absolute; `+n`
    /// / `-n` are relative. A bare `:resize` maximizes along the axis (vim). The
    /// extent is text rows for height (the status line is excluded, as in vim) and
    /// columns for width.
    fn ex_resize(&mut self, axis: SplitDir, args: &str) {
        let arg = args.trim();
        if arg.is_empty() {
            self.maximize_window(axis);
            return;
        }
        let delta = if let Some(rest) = arg.strip_prefix('+') {
            rest.trim().parse::<isize>().ok()
        } else if let Some(rest) = arg.strip_prefix('-') {
            rest.trim().parse::<isize>().ok().map(|n| -n)
        } else {
            // Absolute: aim for `target` and resize by the difference from the
            // current extent.
            match arg.parse::<usize>() {
                Ok(target) => {
                    let rect = self.windows.cur().rect;
                    let current = match axis {
                        SplitDir::Horizontal => rect.height.saturating_sub(1),
                        SplitDir::Vertical => rect.width,
                    };
                    Some(target as isize - current as isize)
                }
                Err(_) => None,
            }
        };
        match delta {
            Some(d) => self.resize_window(axis, d),
            None => self.echo("E487: Argument must be a number"),
        }
    }

    /// `:tab {cmd}` — the `tab` modifier. Makes the next window-opening command
    /// target a **new tab page** (after the current one) instead of a split or
    /// the current window. Mirrors [`Editor::ex_vertical`]: the window-opening
    /// commands are re-routed here; `:tab drop` defers to [`Editor::ex_drop`];
    /// anything else falls through to the user-command resolver.
    ///
    /// `:tab split` is special — it clones the *current* buffer + view into the
    /// new tab (a split made into its own tab). `:tab edit`/`:tab new`/`:tab
    /// enew` open a named or fresh buffer there, exactly like `:tabedit`.
    fn ex_tab(&mut self, args: &str) {
        let (name, _bang, rest) = split_ex(args.trim());
        // What it modifies is a command of its own, disabled or not.
        if !name.is_empty() && self.refuse_disabled(name) {
            return;
        }
        match crate::ex_names::canonical_or_self(name) {
            "split" => self.tab_split(),
            "edit" | "new" | "enew" => {
                if let Some(a) = self.expand_file_arg_or_echo(rest) {
                    self.ex_tabnew(&a);
                }
            }
            "drop" => {
                if let Some(a) = self.expand_file_arg_or_echo(rest) {
                    self.ex_drop(&a, true);
                }
            }
            "" => self.echo("E471: Argument required"),
            _ => self.deferred_commands.push(DeferredCmd::Server {
                cmd: format!("tab {args}"),
                range: None,
            }),
        }
    }

    /// `:drop {file}` / `:tab drop {file}` — focus a window that already shows
    /// `{file}` (in any tab), else open it. With the file already on screen the
    /// `tab` / split distinction is moot: both forms just jump to that window.
    /// Otherwise `:drop` edits it in the current window (`:edit`) and `:tab drop`
    /// opens it in a new tab (`:tabedit`). An empty argument is `E471`.
    fn ex_drop(&mut self, args: &str, in_new_tab: bool) {
        let file = args.trim();
        if file.is_empty() {
            self.echo("E471: Argument required");
            return;
        }
        let path = PathBuf::from(file);
        if let Some(buf) = self.find_buffer_by_path(&path) {
            if let Some((tab_idx, win)) = self.window_showing(buf) {
                self.goto_tab_window(tab_idx, win);
                return;
            }
        }
        if in_new_tab {
            self.ex_tabnew(file);
        } else {
            self.ex_edit(file, false);
        }
    }

    /// `:vertical {cmd}` — the `vertical` modifier. Re-routes the split / resize
    /// commands to their vertical (width-dividing) form.
    fn ex_vertical(&mut self, args: &str) {
        let (name, _bang, rest) = split_ex(args.trim());
        if !name.is_empty() && self.refuse_disabled(name) {
            return;
        }
        match crate::ex_names::canonical_or_self(name) {
            "resize" => self.ex_resize(SplitDir::Vertical, rest),
            "split" => {
                if let Some(a) = self.expand_file_arg_or_echo(rest) {
                    self.ex_split(SplitDir::Vertical, &a);
                }
            }
            "new" => self.ex_new(SplitDir::Vertical, rest),
            "" => self.echo("E471: Argument required"),
            _ => self.deferred_commands.push(DeferredCmd::Server {
                cmd: format!("vertical {args}"),
                range: None,
            }),
        }
    }

    /// `:enew` — open a new, empty `[No Name]` buffer in the window. Reuses a
    /// throwaway current buffer rather than stacking another empty one.
    fn ex_enew(&mut self) {
        if self.current_is_throwaway() {
            return;
        }
        if self.refuse_new_file_buffer() {
            return;
        }
        // Starting to edit a new buffer is a jump: stash the position we leave so
        // `<C-o>` returns here (vim records the pre-jump mark in `do_ecmd`).
        self.record_jump_context();
        let id = self.add_buffer(Buffer::empty());
        self.switch_buffer(id);
    }

    /// `:wall` — write every modified buffer that has a file name. Records a [`PreWrite`]
    /// per such buffer (instead of writing inline) and returns their [`PreWrite::seq`]s,
    /// so `:wqa` can gate its quit on the whole batch's completion; a bare `:wall`
    /// discards them. The server fires (and awaits) each buffer's `BufWritePre` — with
    /// that buffer made current — before committing it, so a mutating format/trim handler
    /// targets the right buffer, exactly as the single-buffer `:w` does. Same path for
    /// local and off-tick (the commit picks the fs).
    ///
    /// A buffer whose file changed on disk since we read it is *not* clobbered
    /// (unless forced with `:wall!`): the safe buffers are still written, and the
    /// conflicting ones skipped. If any was skipped we then switch to the *first*
    /// such buffer and warn — the same way `:q` surfaces the buffer blocking a
    /// quit — so the user lands on the file at risk rather than silently losing
    /// the outside edit. The guard is skipped off-tick (no remote stat on the tick,
    /// same as `ex_write`).
    fn ex_write_all(&mut self, bang: bool) -> Vec<u64> {
        let ids: Vec<BufferId> = self.buffers.map.keys().copied().collect();
        // The disk-change/conflict guard is local-only (off-tick can't stat remotely).
        let fs = (!self.host_fs_offtick).then(|| self.host_fs.clone());
        let mut seqs = Vec::new();
        let mut queued = 0;
        let mut conflict = None;
        for id in ids {
            let (modified_backed, changed) = {
                let buf = &self.buffers.get(id).buffer;
                let backed = buf.modified && buf.path.is_some();
                let changed = backed
                    && !bang
                    && match fs.as_ref() {
                        Some(fs) => buf.disk_changed(&**fs),
                        // Off-tick: what the remote watch reported.
                        None => buf.disk_drifted(),
                    };
                (backed, changed)
            };
            if !modified_backed {
                continue;
            }
            if changed {
                // Don't clobber an outside edit; remember the first such buffer (ids
                // ascend, so this is the lowest-numbered conflict) to surface below.
                conflict.get_or_insert(id);
                continue;
            }
            // Write its own bound path (`None`); the batch quit is gated server-side, so
            // no per-buffer `then_quit`; `:wall` prints its own summary, so `report=false`.
            let seq = self.next_write_seq();
            self.pending_pre_writes.push(PreWrite {
                seq,
                buffer: id,
                path: None,
                then_quit: None,
                report: false,
                range: None,
                force: bang,
            });
            seqs.push(seq);
            queued += 1;
        }
        if let Some(id) = conflict {
            // Surface the first at-risk buffer and warn (the switch clears the message, so
            // set it afterwards); the safe buffers' pre-writes still commit in the drain.
            self.switch_buffer(id);
            self.echo(
                "WARNING: The file has changed on disk since editing started (add ! to override)",
            );
        } else if !self.host_fs_offtick {
            // Local `:wall` echoes a summary of the buffers it will write; off-tick stays
            // quiet, since each ack carries its own `written` echo.
            self.echo(format!("{queued} buffer(s) written"));
        }
        seqs
    }

    /// `:wqa` / `:xa` — write every modified buffer, then quit the editor.
    ///
    /// The writes are now *deferred* (each buffer's `BufWritePre` fires — and may await an
    /// async handler — before its bytes), so the quit can't fire inline: the buffers are
    /// still `[+]` until their writes complete. Core hands the server a [`PendingQuitAll`]
    /// naming the batch's [`PreWrite::seq`]s; the server replays `:qa` only once every one
    /// has completed — a synchronous commit or (off-tick) an ack — and **cancels** the
    /// quit if any fails (the multi-buffer form of `:wq`'s deferred, gated, failure-cancels
    /// quit). A `:wqa` with nothing to save still quits immediately — there's no write to
    /// wait on — exactly as `:qa` would (a modified *no-name* buffer then makes `:qa`
    /// report E37, as in vim).
    fn ex_write_quit_all(&mut self, bang: bool) {
        let seqs = self.ex_write_all(bang);
        if seqs.is_empty() {
            self.ex_quit_all(bang);
        } else {
            self.pending_quit_all = Some(PendingQuitAll { bang, seqs });
        }
    }
}

/// Split the `[x] [count]` arguments of `:delete` (vim's `:d x 3`, `:d 3`, `:dx`):
/// an optional register name that isn't a digit, then an optional positive count.
/// Anything else fails loud: a zero count with *E939*, trailing text with *E488*.
fn parse_register_and_count(args: &str) -> Result<(Option<char>, Option<usize>), String> {
    let mut rest = args.trim_start();
    let mut reg = None;
    if let Some(c) = rest.chars().next() {
        if !c.is_ascii_digit() && super::command::is_register_name(c) {
            reg = Some(c);
            rest = rest[c.len_utf8()..].trim_start();
        }
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let count = if digits > 0 {
        let n: usize = rest[..digits]
            .parse()
            .map_err(|_| "E488: Trailing characters".to_string())?;
        if n == 0 {
            return Err("E939: Positive count required".to_string());
        }
        rest = rest[digits..].trim_start();
        Some(n)
    } else {
        None
    };
    if !rest.is_empty() {
        return Err("E488: Trailing characters".to_string());
    }
    Ok((reg, count))
}

impl Editor {
    /// `:hi[ghlight]`, vim's forms over the highlight registry:
    ///
    /// ```text
    /// :hi                              list every group
    /// :hi {group}                      show one group
    /// :hi [default] {group} {key}={value} ...
    /// :hi [default] link {from} {to}   (`{to}` = NONE removes the link)
    /// :hi clear [{group}]
    /// ```
    ///
    /// The keys bemtvi paints are `guifg`, `guibg`, `guisp` and `gui`; the terminal
    /// ones (`cterm`, `ctermfg`, `ctermbg`, `ctermul`, `term`, `start`, `stop`) and
    /// `font` / `blend` are accepted and ignored, since every client paints true
    /// color. Anything else fails loud.
    fn ex_highlight(&mut self, args: &str) {
        let mut words: Vec<&str> = args.split_whitespace().collect();
        if words.is_empty() {
            self.list_highlights();
            return;
        }
        let default = matches!(words[0], "default" | "def");
        if default {
            words.remove(0);
        }
        match words.as_slice() {
            [] => self.echo("E412: Not enough arguments: \":highlight default\""),
            ["clear"] if !default => self.highlights.clear(),
            ["clear", group] if !default => self.highlights.set(group, HlDef::default()),
            ["clear", ..] => self.echo("E488: Trailing characters"),
            ["link" | "lin" | "li", from, to] => {
                if default && self.highlights.get(from).is_some() {
                    return;
                }
                let def = if to.eq_ignore_ascii_case("none") {
                    HlDef::default()
                } else {
                    HlDef {
                        link: Some((*to).to_string()),
                        ..HlDef::default()
                    }
                };
                self.highlights.set(from, def);
            }
            ["link" | "lin" | "li", ..] => {
                self.echo("E412: Not enough arguments: \":highlight link\"")
            }
            [group] => match self.highlights.get(group) {
                Some(def) => {
                    let line = format_highlight(group, def);
                    self.echo(line);
                }
                None => self.echo(format!("E411: Highlight group not found: {group}")),
            },
            [group, keys @ ..] => {
                if default && self.highlights.get(group).is_some() {
                    return;
                }
                // Merge onto what the group already sets, as vim does; a linked group
                // given attributes stops being a link.
                let mut def = self
                    .highlights
                    .get(group)
                    .filter(|d| d.link.is_none())
                    .cloned()
                    .unwrap_or_default();
                for kv in keys {
                    if let Err(e) = apply_highlight_key(&mut def, kv) {
                        self.echo(e);
                        return;
                    }
                }
                self.highlights.set(group, def);
            }
        }
    }

    /// `:highlight` with no arguments: every defined group, one per line, in a
    /// listing like `:registers`.
    fn list_highlights(&mut self) {
        let mut groups: Vec<(&str, &HlDef)> = self.highlights.iter().collect();
        groups.sort_by(|a, b| a.0.cmp(b.0));
        let lines: Vec<String> = groups
            .into_iter()
            .map(|(name, def)| format_highlight(name, def))
            .collect();
        self.open_scratch_listing("[Highlights]", lines, 0);
    }
}

/// One group as `:highlight` shows it: `Comment xxx guifg=#6c7086 gui=italic`, or
/// `Alias xxx links to Base`.
fn format_highlight(name: &str, def: &HlDef) -> String {
    if let Some(to) = &def.link {
        return format!("{name} xxx links to {to}");
    }
    let mut parts = Vec::new();
    let hex = |c: crate::highlight::Rgb| format!("#{:06x}", c.to_u32());
    let attrs: Vec<&str> = [
        (def.bold, "bold"),
        (def.italic, "italic"),
        (def.underline, "underline"),
        (def.undercurl, "undercurl"),
        (def.strikethrough, "strikethrough"),
        (def.reverse, "reverse"),
    ]
    .into_iter()
    .filter_map(|(on, word)| on.then_some(word))
    .collect();
    if !attrs.is_empty() {
        parts.push(format!("gui={}", attrs.join(",")));
    }
    if let Some(c) = def.fg {
        parts.push(format!("guifg={}", hex(c)));
    }
    if let Some(c) = def.bg {
        parts.push(format!("guibg={}", hex(c)));
    }
    if let Some(c) = def.sp {
        parts.push(format!("guisp={}", hex(c)));
    }
    if parts.is_empty() {
        format!("{name} xxx cleared")
    } else {
        format!("{name} xxx {}", parts.join(" "))
    }
}

/// Apply one `{key}={value}` of `:highlight` to `def`, or the vim error for it.
fn apply_highlight_key(def: &mut HlDef, kv: &str) -> Result<(), String> {
    let Some((key, value)) = kv.split_once('=') else {
        return Err(format!("E416: Missing equal sign: {kv}"));
    };
    let color = |v: &str| -> Result<Option<crate::highlight::Rgb>, String> {
        if v.eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        crate::highlight::parse_color(v)
            .map(Some)
            .ok_or_else(|| format!("E254: Cannot allocate color {v}"))
    };
    match key.to_ascii_lowercase().as_str() {
        "guifg" => def.fg = color(value)?,
        "guibg" => def.bg = color(value)?,
        "guisp" => def.sp = color(value)?,
        "gui" => {
            let (mut bold, mut italic, mut underline, mut undercurl, mut strike, mut reverse) =
                (false, false, false, false, false, false);
            for attr in value.split(',') {
                match attr.to_ascii_lowercase().as_str() {
                    "none" | "" => {}
                    "bold" => bold = true,
                    "italic" => italic = true,
                    "underline" => underline = true,
                    "undercurl" => undercurl = true,
                    "strikethrough" => strike = true,
                    "reverse" | "inverse" => reverse = true,
                    other => return Err(format!("E418: Illegal value: {other}")),
                }
            }
            def.bold = bold;
            def.italic = italic;
            def.underline = underline;
            def.undercurl = undercurl;
            def.strikethrough = strike;
            def.reverse = reverse;
        }
        // Terminal-only and font keys: every client paints true color.
        "cterm" | "ctermfg" | "ctermbg" | "ctermul" | "term" | "start" | "stop" | "font"
        | "blend" => {}
        _ => return Err(format!("E423: Illegal argument: {key}")),
    }
    Ok(())
}
