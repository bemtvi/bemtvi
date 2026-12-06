//! vim help files that mark their inline styles with characters of their own.
//!
//! vim's help format delimits inline code with backticks, which can't hold code that
//! is or contains a backtick (the mark jump `` `a ``, a markdown fence). bemtvi's
//! built-in help (`book/gen/vimdoc.py`) writes `‹code›`, `«bold»` and `⟨italic⟩`
//! instead, and declares the marks on a footer line before the modeline:
//!
//! ```text
//! bemtvi: inline-code=‹› bold=«» italic=⟨⟩
//! ```
//!
//! Every reader of such a file has to show it the same way, the help window
//! (`btv.help`, through `btv._help_inline_marks`) and the picker's preview pane alike,
//! so the rules live here: find the declaration, hide the marks, and report what
//! they styled. A file with no such line is plain vimdoc, untouched.

/// The styles a declaration can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineStyle {
    /// `inline-code=`
    Code,
    /// `bold=`
    Bold,
    /// `italic=`
    Italic,
}

impl InlineStyle {
    /// The style's name in Lua (`"code"`, `"bold"`, `"italic"`).
    pub fn name(self) -> &'static str {
        match self {
            InlineStyle::Code => "code",
            InlineStyle::Bold => "bold",
            InlineStyle::Italic => "italic",
        }
    }

    /// The tree-sitter capture a colorscheme styles this as, the one markdown's
    /// inline code, strong and emphasis use.
    pub fn capture(self) -> &'static str {
        match self {
            InlineStyle::Code => "markup.raw",
            InlineStyle::Bold => "markup.strong",
            InlineStyle::Italic => "markup.italic",
        }
    }
}

/// A styled stretch of a displayed line: byte columns, `end_byte` exclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub style: InlineStyle,
}

/// One declared pair: the open mark, the close mark, and what they style.
type Mark = (char, char, InlineStyle);

/// How far from the end of a file the declaration is looked for.
const MARKER_SEARCH: usize = 5;

/// Parse a declaration line (`bemtvi: inline-code=‹› bold=«»`) into its marks, or
/// `None` when `line` isn't one. An entry naming an unknown style, or not exactly two
/// characters, is skipped.
pub fn parse_marker(line: &str) -> Option<Vec<Mark>> {
    let decl = line.strip_prefix("bemtvi: ")?;
    let mut marks = Vec::new();
    for entry in decl.split_whitespace() {
        let Some((key, pair)) = entry.split_once('=') else {
            continue;
        };
        let style = match key {
            "inline-code" => InlineStyle::Code,
            "bold" => InlineStyle::Bold,
            "italic" => InlineStyle::Italic,
            _ => continue,
        };
        let mut chars = pair.chars();
        if let (Some(open), Some(close), None) = (chars.next(), chars.next(), chars.next()) {
            marks.push((open, close, style));
        }
    }
    (!marks.is_empty()).then_some(marks)
}

/// The rows of `lines` inside a vim help code example, by vim's rule: a line ending in
/// `>` (or `>lang`) at its start or after a space opens one, and a line starting with
/// `<`, or any non-blank line starting in column 1, closes it. The opener and the
/// closer aren't part of the example.
pub fn code_block_rows(lines: &[String]) -> Vec<bool> {
    fn opens(line: &str) -> bool {
        let Some(gt) = line.rfind('>') else {
            return false;
        };
        let lang = &line[gt + 1..];
        lang.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && (gt == 0 || line.as_bytes()[gt - 1] == b' ')
    }
    let mut rows = vec![false; lines.len()];
    let mut in_block = false;
    for (i, line) in lines.iter().enumerate() {
        if in_block {
            if let Some(rest) = line.strip_prefix('<') {
                in_block = opens(rest);
                continue;
            }
            if !line.is_empty() && !line.starts_with([' ', '\t']) {
                in_block = opens(line);
                continue;
            }
            rows[i] = true;
        } else {
            in_block = opens(line);
        }
    }
    rows
}

/// For a file whose last lines declare its marks, hide the marks from `lines` (in
/// place), blank the declaration line, and return the styled spans in the displayed
/// text. Rows `code_rows` flags (a code example) are left alone. Spans nest (bold
/// holding code); inside code every other mark is a literal character, and a close
/// mark with nothing open is dropped. Returns `None`, touching nothing, for a file
/// without a declaration.
pub fn strip_inline_marks(lines: &mut [String], code_rows: &[bool]) -> Option<Vec<InlineSpan>> {
    let from = lines.len().saturating_sub(MARKER_SEARCH);
    let (at, marks) = (from..lines.len())
        .rev()
        .find_map(|i| parse_marker(&lines[i]).map(|m| (i, m)))?;
    lines[at].clear();
    let mut spans = Vec::new();
    for (row, line) in lines.iter_mut().enumerate() {
        if code_rows.get(row).copied().unwrap_or(false) {
            continue;
        }
        if !line
            .chars()
            .any(|c| marks.iter().any(|m| m.0 == c || m.1 == c))
        {
            continue;
        }
        let mut out = String::with_capacity(line.len());
        // Open spans: their mark and where their text starts in `out`.
        let mut stack: Vec<(&Mark, usize)> = Vec::new();
        for c in line.chars() {
            let in_code = stack.last().is_some_and(|(m, _)| m.2 == InlineStyle::Code);
            if let Some(&(mark, start)) = stack.last().filter(|(m, _)| m.1 == c) {
                stack.pop();
                if out.len() > start {
                    spans.push(InlineSpan {
                        line: row,
                        start_byte: start,
                        end_byte: out.len(),
                        style: mark.2,
                    });
                }
            } else if in_code {
                out.push(c);
            } else if let Some(mark) = marks.iter().find(|m| m.0 == c) {
                stack.push((mark, out.len()));
            } else if !marks.iter().any(|m| m.1 == c) {
                out.push(c);
            }
        }
        *line = out;
    }
    spans.sort_by_key(|s| (s.line, s.start_byte));
    Some(spans)
}
