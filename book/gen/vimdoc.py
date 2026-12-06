#!/usr/bin/env python3
"""Generate the built-in `:help` files from the bemtvi book.

`:help` serves the same text the book renders: the guide, the user manual, the
reference and the `btv.*` API pages. This turns each of those pages into a vim
help file under crates/bemtvi-lua/runtime/doc/ (compiled into the binary), plus
`bemtvi.txt` (the contents) and the `tags` index.

panvimdoc <https://github.com/kdheepak/panvimdoc> (MIT, Dheepak Krishnamurthy),
run through pandoc, does the vimdoc layout: the 78-column wrap, the numbered
section headings, the table of contents. This script owns everything else:

  * The TAGS. panvimdoc names a heading's tag after its project and text
    (`*btv.buf-btv.buf.name(bufnr)*`); this replaces each with the tag a user
    types: `*btv.buf.name()*` for a function, `*'scrolloff'*` and `*'so'*` for an
    option, `*:substitute*` and `*:s*` for a command, and `*<anchor>*` for
    a section of the manual.
  * The LINKS. A link to another book page becomes a `|tag|` for that page or
    section, so `<C-]>` follows it. A link out of the book keeps its URL.
  * What doesn't belong in help: the page's own H1 (it becomes the title line),
    and the API pages' "Defined in" footers.

It fails the build when a link names a page or section with no tag, or two
headings want the same tag.

The output is committed and checked for freshness in CI, so it must be
reproducible: panvimdoc is pinned by commit, CI pins pandoc's version, and the
dated second header line and pandoc's curly quotes are normalized away.

Run after generate.py (which writes the API pages and SUMMARY.md):

    python3 book/gen/generate.py && python3 book/gen/vimdoc.py

Requires pandoc 3 and git (to fetch panvimdoc into book/gen/.panvimdoc on first
run). Stdlib only.
"""

import os
import re
import subprocess
import sys

sys.dont_write_bytecode = True  # importing generate.py must not leave __pycache__
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import generate as G  # noqa: E402  (the shared paths, guards and parsers)

OUT_DIR = os.path.join(G.REPO_ROOT, "crates", "bemtvi-lua", "runtime", "doc")
PANVIMDOC_DIR = os.path.join(G.GEN_DIR, ".panvimdoc")
PANVIMDOC_URL = "https://github.com/kdheepak/panvimdoc.git"
# Bump deliberately; the same pin the first-party plugins' gen-vimdoc.sh use.
PANVIMDOC_REF = "1f9433df889d4ab3daa5ea52c7069cb489ad47d6"
SUMMARY = os.path.join(G.SRC_DIR, "SUMMARY.md")
# The parts of the book that ship as help, by directory under book/src/.
SCOPE = ("guide/", "manual/", "reference/", "api/")
WIDTH = 78

SUMMARY_LINK_RE = re.compile(r"^(\s*)- \[([^\]]+)\]\(([^)]+)\)")
HEADING_RE = re.compile(r"^(#{1,6})\s+(.*?)\s*$")
ANCHOR_ATTR_RE = re.compile(r"\s*\{#([^}\s]+)\}\s*$")
SUB_FOOTER_RE = re.compile(r"^<sub>Defined in .*</sub>\s*$")
CODE_SPAN_RE = re.compile(r"(`+)(.+?)\1")
# A fence line: three or more backticks or tildes and an info string with no backtick
# (a line opening with an inline ``` `` ``` span is prose, not a fence).
FENCE_RE = re.compile(r"^\s{0,3}(`{3,}|~{3,})[^`]*$")


class Fences:
    """Tracks whether the lines fed in order are inside a fenced code block."""

    def __init__(self):
        self.open = None

    def step(self, line):
        """Feed `line`; True when it is a fence line or inside a block."""
        m = FENCE_RE.match(line)
        if self.open is None:
            if m:
                self.open = m.group(1)
                return True
            return False
        if m and m.group(1)[0] == self.open[0] and len(m.group(1)) >= len(self.open) and not line.strip()[len(m.group(1)):]:
            self.open = None
        return True


def die(msg):
    G.die("vimdoc: " + msg)


# ---------------------------------------------------------------------------
# Pages and headings
# ---------------------------------------------------------------------------


def book_pages():
    """[(path under src/, title)] in table-of-contents order, for the pages in SCOPE."""
    if not os.path.isfile(SUMMARY):
        die("book/src/SUMMARY.md is missing; run book/gen/generate.py first")
    text = G.read_text(SUMMARY)
    text = text[text.index("-->") + 3:] if text.lstrip().startswith("<!--") else text
    out = []
    for line in text.split("\n"):
        m = SUMMARY_LINK_RE.match(line)
        if m and m.group(3).startswith(SCOPE):
            out.append((m.group(3), m.group(2)))
    return out


def page_stem(page):
    """The file name a page's help is written to (without `.txt`): `btv.buf` for an API
    page, the page's own name for the rest (`moving`, as vim has `motion.txt`)."""
    name = os.path.splitext(os.path.basename(page))[0]
    # The API overview is `api/index.md`; `index` is vim's key index (`keys`, below).
    return "api" if page == "api/index.md" else name


def mdbook_slug(text):
    """mdBook's heading id: lowercased, whitespace to `-`, only alphanumerics, `-`
    and `_` kept (what `normalize_id` does)."""
    out = []
    for ch in text.strip().lower():
        if ch.isalnum() or ch in "-_":
            out.append(ch)
        elif ch.isspace():
            out.append("-")
    return "".join(out)


def plain(text):
    """A heading's text as it reads: no code backticks, emphasis or link syntax."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"`+([^`]*)`+", r"\1", text)
    return text.replace("**", "").replace("\\", "")


def headings(lines):
    """[(index, level, plain text, anchor)] for every heading outside code fences,
    with mdBook's anchors (an explicit `{#id}`, else the slug, `-1`/`-2` on repeats)."""
    out = []
    seen = {}
    fences = Fences()
    for i, line in enumerate(lines):
        if fences.step(line):
            continue
        m = HEADING_RE.match(line)
        if not m:
            continue
        text = m.group(2)
        a = ANCHOR_ATTR_RE.search(text)
        if a:
            anchor = a.group(1)
            text = text[: a.start()]
        else:
            base = mdbook_slug(plain(text))
            n = seen.get(base, 0)
            anchor = base if n == 0 else "%s-%d" % (base, n)
            seen[base] = n + 1
        out.append((i, len(m.group(1)), plain(text).strip(), anchor))
    return out


# ---------------------------------------------------------------------------
# Tags
# ---------------------------------------------------------------------------


def command_spellings():
    """{canonical: [spellings]} from ex_names.rs's `COMMANDS`."""
    src = G.read_text(G.EX_NAMES_RS)
    start = src.find("const COMMANDS")
    table = src[start : src.index("\n];", start)]
    out = {}
    for canon, spellings in re.findall(r'\(\s*"([^"]+)",\s*&\[([^\]]*)\]', table):
        out[canon] = re.findall(r'"([^"]+)"', spellings)
    return out


def command_tags(name, spellings):
    """A command's tags: `:name`, its shortest spelling, and any spelling that isn't
    an abbreviation of the name (`:x` and `:exit` for `:wq`)."""
    tags = [":" + name]
    words = spellings.get(name, [])
    prefixes = sorted((s for s in words if name.startswith(s)), key=len)
    if prefixes and prefixes[0] != name:
        tags.append(":" + prefixes[0])
    # Another word for the command (`:cgetbuffer` for `:cbuffer`) comes with its own
    # abbreviations: tag the word and its shortest spelling, not every one between.
    others = [w for w in words if not name.startswith(w)]
    for w in others:
        if any(o != w and o.startswith(w) for o in others):
            continue  # an abbreviation of a longer word
        short = min((o for o in others if w.startswith(o)), key=len)
        for t in (":" + short, ":" + w):
            if t not in tags:
                tags.append(t)
    return tags


API_FN_RE = re.compile(r"^(btv(?:\.[A-Za-z0-9_]+)+)\s*(\()?")
API_METHOD_RE = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*):([A-Za-z_][A-Za-z0-9_]*)\s*\(")


def api_tag(text, ns):
    """`btv.buf.name(bufnr)` → `btv.buf.name()`; a value → its dotted name; a handle
    method `View:mount(opts)` → `btv.view-View:mount()`."""
    m = API_FN_RE.match(text)
    if m:
        return m.group(1) + ("()" if m.group(2) else "")
    m = API_METHOD_RE.match(text)
    if m:
        return "%s-%s:%s()" % (ns, m.group(1), m.group(2))
    return None


# The key index's sections, by `##` heading, and the prefix vim gives a key's tag in
# that mode (`i_CTRL-T`). A section missing here gets no key tags: its keys belong to
# one buffer or layer (the panels, Helix, modeless), or aren't bound at all.
KEY_MODES = {
    "Normal mode": "",
    "Operator-pending mode": "",
    "Visual mode": "v_",
    "Select mode": "s_",
    "Insert mode": "i_",
    "Command-line mode": "c_",
    "Terminal mode": "t_",
    "Mouse": "",
}
TABLE_SEP_RE = re.compile(r"^\|\s*:?-{3,}")
EVENT_RE = re.compile(r"^[A-Z][A-Za-z]+$")


def cell_codes(cell):
    """The inline-code tokens of a table cell, markdown escapes taken out."""
    return [m.group(2).strip().replace("\\|", "|") for m in CODE_SPAN_RE.finditer(cell)]


def key_tags(token, prefix):
    """A key's tags: bemtvi's notation without its count or placeholder (`{count}f{char}`
    → `f`), behind the mode's prefix, plus vim's spelling of a Ctrl key (`CTRL-O`,
    `i_CTRL-T`, `CTRL-W_d`)."""
    key = re.sub(r"^\{count\}", "", token)
    key = re.sub(r"(\{[^}]*\})+$", "", key)
    if not key or re.search(r"[\s|*…]", key) or key.startswith(":"):
        return []
    tags = [prefix + key]
    m = re.match(r"^<C-(.)>([^<]*)$", key)
    if m:
        tags.append(prefix + "CTRL-" + m.group(1).upper() + ("_" + m.group(2) if m.group(2) else ""))
    return tags


def row_tags(page, lines):
    """[(first token as rendered, [tags])] for the table rows of the key index and the
    events page, in page order: what `finish` tags in place, since a row is no heading."""
    out = []
    section = None
    fences = Fences()
    for i, line in enumerate(lines):
        if fences.step(line):
            continue
        m = HEADING_RE.match(line)
        if m and len(m.group(1)) == 2:
            section = plain(m.group(2)).strip()
        if not line.startswith("|") or TABLE_SEP_RE.match(line):
            continue
        if i + 1 < len(lines) and TABLE_SEP_RE.match(lines[i + 1]):
            continue  # a header row
        cell = re.split(r"(?<!\\)\|", line)[1]
        codes = cell_codes(cell)
        if not codes:
            continue
        tags = []
        if page == "reference/keys.md":
            if section not in KEY_MODES:
                continue
            for c in codes:
                tags += key_tags(c, KEY_MODES[section])
        else:
            tags = [c for c in codes if EVENT_RE.match(c)]
        if tags:
            out.append((codes[0], tags))
    return out


# vim's names for the chapters bemtvi has an equivalent of, so `:help motion`,
# `:help pattern` or `:help quickfix` land where a vim user expects instead of on
# whichever section happens to share the word. They join the page's own tag.
PAGE_ALIASES = {
    "manual/moving.md": ["motion.txt", "motion", "motions"],
    "manual/changing.md": ["change.txt", "change"],
    "manual/undo-repeat.md": ["repeat.txt", "repeat"],
    "manual/patterns.md": ["pattern.txt", "pattern", "search-pattern"],
    "manual/folding.md": ["fold.txt"],
    "manual/indentation.md": ["indent.txt"],
    "manual/files.md": ["editing.txt", "edit-files"],
    "manual/windows.md": ["tabpage.txt", "tabpage"],
    "manual/lists.md": ["quickfix.txt", "quickfix"],
    "manual/modes.md": ["vim-modes"],
    "manual/visual.md": ["visual-mode"],
    "manual/help.md": ["helphelp.txt"],
    "reference/autocmd-events.md": ["autocmd.txt", "autocmd", "autocommand"],
    "reference/keys.md": ["index.txt", "index"],
}
# Pages about another editing model. Their sections always carry the page's name
# (`helix-mode-motions`), so a word vim users know (`motions`, `registers`) never
# lands in Helix or modeless editing.
QUALIFIED_PAGES = {"manual/helix-mode.md", "manual/modeless.md", "manual/multicursor.md"}


def wanted_tags(page, heads, lines, ctx):
    """{heading index: [tags]} for the headings that become tagged help headings (the
    page's `##` and `###`), plus the page's own tags. A heading with no special form
    gets a section tag, settled later (`section_tags`)."""
    stem = page_stem(page)
    ns = stem if page.startswith("api/") else None
    page_tags = ([ns] if ns else [stem]) + PAGE_ALIASES.get(page, [])
    tags = {}
    for i, level, text, anchor in heads:
        if level not in (2, 3):
            continue
        line = lines[i]
        t = None
        if page == "reference/options.md":
            m = G.OPTION_HEAD_RE.match(line)
            if m:
                facts = next((l for l in lines[i + 1 :] if l.strip()), "")
                spell = re.findall(r"`'([a-z_]+)'`", facts.split(" · ")[0]) if " · " in facts else []
                t = ["'%s'" % m.group(1)] + ["'%s'" % s for s in spell]
        elif page == "reference/ex-commands.md":
            m = G.COMMAND_HEAD_RE.match(line)
            if m:
                t = command_tags(m.group(1), ctx["commands"])
        elif ns:
            a = api_tag(text, ns)
            if a:
                t = [a]
        tags[i] = t  # None: a section tag, decided once every page is read
    return page_tags, tags


# The contents page's own tags: `:help bemtvi`, and one per part of the book.
INDEX_TAGS = ("bemtvi.txt", "bemtvi", "bemtvi-manual", "guide", "user-manual", "reference")


def section_tags(pages):
    """Settle the section tags: the bare `<anchor>` when no other page has a section
    with that anchor and no page, option, command, API, key or event tag is spelled
    that way, else `<page>-<anchor>`. The generator fails if that still clashes."""
    def word(anchor):
        # `resume--leaderfr` / `matching-brackets-` read better as tags without the
        # doubled and dangling dashes the dropped punctuation left.
        return re.sub(r"-+", "-", anchor).strip("-") or "section"

    count = {}
    for p in pages:
        for i, t in p["tags"].items():
            if t is None:
                w = word(p["anchor"][i])
                count[w] = count.get(w, 0) + 1
    taken = set(INDEX_TAGS)
    for p in pages:
        taken |= set(p["page_tags"]) | {p["stem"] + "-contents"}
        taken |= {t for ts in p["tags"].values() if ts for t in ts}
        taken |= {t for _, ts in p["rows"] for t in ts}
    for p in pages:
        name = os.path.splitext(os.path.basename(p["page"]))[0]
        for i, t in p["tags"].items():
            if t is None:
                a = word(p["anchor"][i])
                tag = a
                if count[a] > 1 or tag in taken or p["page"] in QUALIFIED_PAGES:
                    tag = "%s-%s" % (name, a)
                p["tags"][i] = [tag]


# ---------------------------------------------------------------------------
# Markdown in, for panvimdoc
# ---------------------------------------------------------------------------


def link_tag(pages_by_path, page, target):
    """The tag a book link points at, or None for a link out of the book."""
    if target.startswith(("http://", "https://", "mailto:", "//")):
        return None
    path, _, anchor = target.partition("#")
    if path == "":
        dest = page
    else:
        dest = os.path.normpath(os.path.join(os.path.dirname(page), path)).replace(os.sep, "/")
    p = pages_by_path.get(dest)
    if p is None:
        if dest.startswith(SCOPE) and dest.endswith(".md"):
            die("%s links to %s, which isn't a book page in scope" % (page, target))
        return None  # a book page that doesn't ship as help: `prepare_markdown` links the site
    if not anchor:
        return p["page_tags"][0]
    tag = p["anchor_tag"].get(anchor)
    if tag is None:
        die("%s links to %s: no heading there has the anchor #%s" % (page, target, anchor))
    return tag


SITE = "https://bemtvi.github.io/bemtvi/"


def site_url(page, target):
    """A link out of the help: kept as is when absolute, else the book page's URL on
    the site (a relative `.md` link means nothing in a help file)."""
    if target.startswith(("http://", "https://", "mailto:", "//")):
        return target
    path, _, anchor = target.partition("#")
    dest = os.path.normpath(os.path.join(os.path.dirname(page), path)).replace(os.sep, "/")
    if dest.endswith(".md"):
        dest = dest[:-3] + ".html"
    return SITE + dest + ("#" + anchor if anchor else "")


# A book link becomes this code span, which `finish` turns into the `|tag|`.
LINK_OPEN, LINK_CLOSE = "\u27e6", "\u27e7"
WJ = "\u2060"
# A `|` that a table cell's code span escaped (`{count}\|`): markdown needs the
# backslash to keep the cell whole, but pandoc leaves it in the code. It travels as this
# character, which `finish` turns back into a bare `|`.
PIPE = "\ue000"


# A markdown link whose label may hold code spans (``[`:vimgrep`](…)``).
MD_LINK_RE = re.compile(r"(!?)\[((?:`[^`]*`|[^\]`])*)\]\(([^)\s]+)\)")


def sub_links(line, repl):
    """Replace the markdown links in `line` with `repl(match)`, except inside inline
    code spans (where `[x](y)` is code)."""
    spans = [m.span() for m in CODE_SPAN_RE.finditer(line)]
    out, pos = [], 0
    for m in MD_LINK_RE.finditer(line):
        if any(a < m.start() < b for a, b in spans):
            continue  # starts inside a code span
        out.append(line[pos : m.start()])
        out.append(repl(m))
        pos = m.end()
    out.append(line[pos:])
    return "".join(out)


def prepare_markdown(p, pages_by_path):
    """The page's markdown as panvimdoc should see it."""
    lines = p["lines"]
    out = []
    fences = Fences()
    first_h1 = p["heads"][0][0] if p["heads"] and p["heads"][0][1] == 1 else None
    for i, line in enumerate(lines):
        if fences.step(line):
            out.append(line)
            continue
        if i == first_h1 or SUB_FOOTER_RE.match(line):
            continue

        def repl(m):
            bang, label, target = m.group(1), m.group(2), m.group(3).strip()
            if bang:
                return ""  # an image has no place in a help file
            tag = link_tag(pages_by_path, p["page"], target)
            if tag is None:
                return "[%s](%s)" % (label, site_url(p["page"], target))
            link = "`%s%s%s`" % (LINK_OPEN, tag, LINK_CLOSE)
            # `['scrolloff'](#scrolloff)` would read 'scrolloff' |'scrolloff'|.
            return link if plain(label).strip() == tag else "%s %s" % (label, link)

        # panvimdoc turns an inline `:h foo` into the link |foo|; a usage line such
        # as `:h [{topic}]` is code, so a word joiner keeps it from matching (and is
        # taken out again in `finish`).
        line = re.sub(r"`:h ", "`:h" + WJ + " ", line)
        if line.startswith("|"):
            # `\\|` in a cell is a `\|` in the code (vim's regex alternation), and
            # this keeps its backslash: only the escaping one goes.
            line = CODE_SPAN_RE.sub(lambda m: m.group(0).replace("\\|", PIPE), line)
        out.append(sub_links(line, repl))
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------------------
# panvimdoc
# ---------------------------------------------------------------------------


def ensure_panvimdoc():
    script = os.path.join(PANVIMDOC_DIR, "scripts", "panvimdoc.lua")
    if os.path.isfile(script):
        head = subprocess.run(
            ["git", "-C", PANVIMDOC_DIR, "rev-parse", "HEAD"], capture_output=True, text=True
        ).stdout.strip()
        if head == PANVIMDOC_REF:
            return
    print("  fetching panvimdoc @ %s into book/gen/.panvimdoc" % PANVIMDOC_REF[:12])
    subprocess.run(["rm", "-rf", PANVIMDOC_DIR], check=True)
    subprocess.run(["git", "clone", "--quiet", PANVIMDOC_URL, PANVIMDOC_DIR], check=True)
    subprocess.run(["git", "-C", PANVIMDOC_DIR, "checkout", "--quiet", PANVIMDOC_REF], check=True)


def pandoc_version():
    try:
        out = subprocess.run(["pandoc", "--version"], capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError):
        die("pandoc (3 or later) is required")
    return out.stdout.split("\n")[0]


def run_panvimdoc(stem, title, markdown):
    scripts = os.path.join(PANVIMDOC_DIR, "scripts")
    args = [
        "pandoc",
        "--shift-heading-level-by=-1",
        "--metadata=project:" + stem,
        "--metadata=vimversion:bemtvi",
        "--metadata=toc:true",
        "--metadata=description:" + title,
        "--metadata=titledatepattern:%Y %B %d",
        "--metadata=dedupsubheadings:true",
        "--metadata=ignorerawblocks:true",
        "--metadata=docmapping:false",
        "--metadata=docmappingproject:true",
        "--metadata=treesitter:true",
        "--metadata=incrementheadinglevelby:0",
        "--lua-filter=" + os.path.join(scripts, "include-files.lua"),
        "--lua-filter=" + os.path.join(scripts, "skip-blocks.lua"),
        "-f",
        "markdown",
        "-t",
        # panvimdoc's writer with bemtvi's table rendering (see the script).
        os.path.join(G.GEN_DIR, "panvimdoc-bemtvi.lua"),
    ]
    res = subprocess.run(args, input=markdown, capture_output=True, text=True)
    if res.returncode != 0:
        die("pandoc failed on %s:\n%s" % (stem, res.stderr))
    return res.stdout


# ---------------------------------------------------------------------------
# Help text out
# ---------------------------------------------------------------------------

QUOTES = {"\u2018": "'", "\u2019": "'", "\u201c": '"', "\u201d": '"'}


# The footer line that tells the help window this file writes inline code as ‹code›
# (`panvimdoc-bemtvi.lua`), so it hides the marks and never reads a backtick as code.
# prelude/help.lua matches it exactly (`render.INLINE_MARKER`).
INLINE_MARKER = "bemtvi: inline-code=‹› bold=«» italic=⟨⟩"


# A code fence as panvimdoc writes it: `>` or `>lang`, alone on its line.
FENCE_LINE_RE = re.compile(r"^\s*>[a-z0-9]*$")


def right_align(left, tags):
    if not left:
        # Tags alone: as many right-aligned lines as they need.
        rows, cur = [], ""
        for t in ("*%s*" % t for t in tags):
            if cur and len(cur) + 1 + len(t) > WIDTH:
                rows.append(cur)
                cur = t
            else:
                cur = (cur + " " + t) if cur else t
        rows.append(cur)
        return "\n".join(" " * max(0, WIDTH - len(r)) + r for r in rows)
    right = " ".join("*%s*" % t for t in tags)
    if len(left) + 1 + len(right) <= WIDTH:
        return left + " " * (WIDTH - len(left) - len(right)) + right
    # Too long for one line: the tags go right-aligned on the lines above.
    return right_align("", tags) + "\n" + left


def finish(p, text):
    """Normalize panvimdoc's output and put our tags in place of its own."""
    for a, b in QUOTES.items():
        text = text.replace(a, b)
    # A link in a table cell lost its backticks to pandoc's plain table writer.
    # (Its code marks are gone too when it sat in a table cell: pandoc's plain table
    # writer drops them.)
    text = re.sub("‹?%s([^%s]+)%s›?" % (LINK_OPEN, LINK_CLOSE, LINK_CLOSE), r"|\1|", text)
    text = text.replace(WJ, "").replace(PIPE, "|")
    lines = text.split("\n")
    # Line 2 is "For bemtvi    Last change: <date>": the date would break freshness.
    if len(lines) > 1 and "Last change:" in lines[1]:
        del lines[1]
    # The page's own tags, right-aligned under the title.
    lines.insert(1, right_align("", p["page_tags"]))

    want = [p["tags"][i] for i, level, _, _ in p["heads"] if level in (2, 3)]
    texts = [t for i, level, t, _ in p["heads"] if level in (2, 3)]
    # Body headings carry panvimdoc's tag at the end of the line, after a `===`
    # rule (a section) or as an upper-cased line (a subsection). The TOC comes
    # first and ends in `|links|`, not `*tags*`.
    # The tag runs from the project prefix to the line's last `*`: a heading's text can
    # hold a `*` of its own (`btv.* vs vim.*`).
    auto_head = re.compile(r"^(\S.*?)\s*\*(%s-.*)\*$" % re.escape(p["stem"]))
    rename = {}
    k = 0
    out = []
    in_code = False
    for line in lines:
        if in_code:
            if line.startswith("<") or (line and not line[0].isspace()):
                in_code = False
            else:
                out.append(line)
                continue
        # A line ending in ` >` (or ` >lang`) opens a code example in vim's help and in
        # the help window. panvimdoc writes each real fence alone on its line; prose or
        # a table row that wraps onto one (`1 when >1`) would swallow the rows after it
        # into a block. A no-break space before the `>` reads the same and opens nothing.
        if not FENCE_LINE_RE.match(line):
            fake = re.search(r" >[a-z0-9]*$", line)
            if fake:
                line = line[: fake.start()] + "\u00a0" + line[fake.start() + 1 :]
        m = auto_head.match(line)
        if m and not line.startswith(" "):
            auto = m.group(2)
            if auto == p["stem"] + "-table-of-contents":
                out.append(right_align("Contents", [p["stem"] + "-contents"]))
                continue
            if k >= len(want):
                die("%s: more tagged headings in the help than in the page" % p["page"])
            left = m.group(1)
            sec = re.match(r"^(\d+\. )", left)
            left = (sec.group(1) if sec else "") + texts[k]
            rename[auto] = want[k][0]
            out.append(right_align(left, want[k]))
            k += 1
        else:
            out.append(line)
        if FENCE_LINE_RE.match(line):
            in_code = True
    if k != len(want):
        found = list(rename)
        die(
            "%s: %d tagged headings in the page, %d in the help\n  page: %s\n  help: %s"
            % (p["page"], len(want), k, texts, found)
        )
    out = tag_rows(p, out)
    text = "\n".join(out)

    # The table of contents lists the same headings in the same order: rename its
    # links by position (two headings can share panvimdoc's tag, so not by name).
    toc_lines = text.split("\n")
    j = 0
    last_toc = 0
    in_toc = False
    for n, line in enumerate(toc_lines):
        if line.startswith("Contents ") and line.endswith("*%s-contents*" % p["stem"]):
            in_toc = True
            continue
        if in_toc:
            if line.startswith("=" * WIDTH):
                break
            m = re.search(r"\|([^|]+)\|$", line)
            if m and j < len(want):
                left = line[: m.start()].rstrip()
                if left.startswith("  - "):
                    left = "  - " + texts[j]
                else:
                    sec = re.match(r"^(\d+\. )", left)
                    left = (sec.group(1) if sec else "") + texts[j]
                link = "|%s|" % want[j][0]
                toc_lines[n] = left + " " * max(1, WIDTH - len(left) - len(link)) + link
                j += 1
                last_toc = n
    # panvimdoc runs the page's opening prose straight on from the last entry.
    if j and toc_lines[last_toc + 1].strip():
        toc_lines.insert(last_toc + 1, "")
    text = "\n".join(toc_lines)
    # The inline-code marker goes on the line before the modeline.
    text = re.sub(r"\n(vim:tw=78:[^\n]*)\n?$", "\n%s\n\\1\n" % INLINE_MARKER, text)
    if INLINE_MARKER not in text:
        die("%s: no modeline to put the inline-code marker before" % p["page"])
    # A trailing-whitespace line is noise in a committed file.
    text = "\n".join(l.rstrip() for l in text.split("\n"))
    return text.rstrip("\n") + "\n"


def marks_balance(line):
    """Whether `line` pairs its ‹› «» ⟨⟩ marks: nested properly, nothing left open, and
    no style mark inside code (where the help window reads it as a character)."""
    stack = []
    pairs = {"‹": "›", "«": "»", "⟨": "⟩"}
    closers = set(pairs.values())
    for ch in line:
        if stack and stack[-1] == "‹":
            if ch == "›":
                stack.pop()
            elif ch in pairs or ch in closers:
                return False
        elif ch in pairs:
            stack.append(ch)
        elif ch in closers:
            if not stack or pairs[stack[-1]] != ch:
                return False
            stack.pop()
    return not stack


def tag_rows(p, lines):
    """Put each table row's tags on their own right-aligned line above the row, the way
    vim's `autocmd.txt` tags an event. A tag that an earlier row already placed is
    left off (a key listed in two tables), and each row is looked for after the last,
    so a token repeated in prose can't catch it."""
    seen = set()
    out = list(lines)
    pos = 0
    for token, tags in p["rows"]:
        tags = [t for t in dict.fromkeys(tags) if t not in seen]
        # The token is code, so the row shows it between ‹› marks.
        shown = re.escape(token)
        row = re.compile(r"^\s+(?:‹%s›|%s)(\s|$)" % (shown, shown))
        n = next((n for n in range(pos, len(out)) if row.match(out[n])), None)
        if n is None:
            die("%s: no table row starting %r in the help" % (p["page"], token))
        pos = n + 1
        if tags:
            seen.update(tags)
            out.insert(n, right_align("", tags))
            pos += 1
    p["row_tags"] = seen
    return out


def index_file(pages):
    """`bemtvi.txt`: the contents of the manual, one link per page."""
    title = "The bemtvi manual"
    out = ["*bemtvi.txt*" + " " * (WIDTH - len("*bemtvi.txt*") - len(title)) + title]
    out.append(right_align("", ["bemtvi", "bemtvi-manual"]))
    out.append("")
    out.append("bemtvi's documentation: the same text as the book at")
    out.append("<https://bemtvi.github.io/bemtvi/>. On a link, CTRL-] or <CR> follows it")
    out.append("and CTRL-T comes back. ‹:help› with no topic searches every topic.")
    groups = [
        ("guide/", "Getting started", "guide"),
        ("manual/", "The user manual", "user-manual"),
        ("reference/", "Reference", "reference"),
        ("api/", "The btv.* API", None),
    ]
    for prefix, heading, tag in groups:
        out.append("")
        out.append("=" * WIDTH)
        out.append(right_align(heading, [tag]) if tag else heading)
        out.append("")
        for p in pages:
            if p["page"].startswith(prefix):
                link = "|%s|" % p["page_tags"][0]
                out.append(p["title"] + " " * max(1, WIDTH - len(p["title"]) - len(link)) + link)
    out.append("")
    out.append(INLINE_MARKER)
    out.append(" vim:tw=78:ts=8:noet:ft=help:norl:")
    return "\n".join(out) + "\n"


# The help-target rules of prelude/help.lua (and vim's helptags): whitespace on both
# sides, no space, tab or `|` inside, and none inside a `>` code example.
def targets(text):
    out = []
    in_example = False
    for row, line in enumerate(text.split("\n"), 1):
        if in_example and (line == "" or line[0] in " \t"):
            continue
        for m in re.finditer(r"(?:(?<=[ \t])|^)\*([^*\s|]+)\*(?=[ \t]|$)", line):
            out.append((m.group(1), row))
        in_example = re.search(r"(^| )>[a-z0-9]*$", line) is not None
    return out


def links(text):
    out = []
    in_example = False
    for line in text.split("\n"):
        if in_example and (line == "" or line[0] in " \t"):
            continue
        # A `|` in an inline code span (‹a\|b›, ‹:h [{topic}]›) is code, not a link.
        # vim's hot link: no `"`, `*` or `|` inside, and not after a backslash, nor
        # glued to a word (`${1|a,b,c|}`, a snippet choice, isn't a link).
        out += re.findall(r'(?<![\\\w])\|([^"*|\s]+)\|', re.sub(r"‹[^›]*›", "", line))
        in_example = re.search(r"(^| )>[a-z0-9]*$", line) is not None
    return out


def main():
    print("Generating the built-in help from the book...")
    print("  %s" % pandoc_version())
    ensure_panvimdoc()
    ctx = {"commands": command_spellings()}
    pages = []
    for page, title in book_pages():
        lines = G.read_text(os.path.join(G.SRC_DIR, page)).split("\n")
        heads = headings(lines)
        page_tags, tags = wanted_tags(page, heads, lines, ctx)
        pages.append(
            {
                "page": page,
                "title": title,
                "stem": page_stem(page),
                "lines": lines,
                "heads": heads,
                "page_tags": page_tags,
                "tags": tags,
                "anchor": {i: a for i, _, _, a in heads},
                "rows": row_tags(page, lines)
                if page in ("reference/keys.md", "reference/autocmd-events.md")
                else [],
            }
        )
    stems = [p["stem"] for p in pages]
    dup = sorted({s for s in stems if stems.count(s) > 1})
    if dup:
        die("two pages would write the same help file: %s" % ", ".join(dup))
    section_tags(pages)
    for p in pages:
        # A link to a heading with no tag of its own (a `####`, the page's `#`) lands
        # on the nearest tagged heading above it, or on the page.
        p["anchor_tag"] = {}
        last = p["page_tags"][0]
        for i, level, _, anchor in p["heads"]:
            if i in p["tags"]:
                last = p["tags"][i][0]
            p["anchor_tag"][anchor] = last if level != 1 else p["page_tags"][0]
    by_path = {p["page"]: p for p in pages}

    os.makedirs(OUT_DIR, exist_ok=True)
    files = {}
    for p in pages:
        md = prepare_markdown(p, by_path)
        files[p["stem"] + ".txt"] = finish(p, run_panvimdoc(p["stem"], p["title"], md))
    files["bemtvi.txt"] = index_file(pages)

    for name, text in sorted(files.items()):
        # The book's HTML escaping (`->` as `-&gt;`) must not reach a help file.
        for bad in ("&gt;", "&lt;", "&amp;", LINK_OPEN, LINK_CLOSE, WJ, PIPE):
            if bad in text:
                die("%s still holds %r" % (name, bad))
    # Every tag is one this script placed. A `*word*` in a table cell (pandoc's plain
    # table writer drops the backticks around it) or in prose would claim a topic.
    placed = set(INDEX_TAGS)
    for p in pages:
        placed |= {p["stem"] + ".txt", p["stem"] + "-contents"} | set(p["page_tags"])
        placed |= {t for ts in p["tags"].values() for t in ts} | p.get("row_tags", set())
    stray = sorted({(n, t) for n, text in files.items() for t, _ in targets(text) if t not in placed})
    if stray:
        die("tags the book didn't mean to define (a `*word*` that lost its backticks?):\n  "
            + "\n  ".join("%s: *%s*" % s for s in stray))
    # In a file marked inline-code=‹›, every ‹ outside a code block opens a span the
    # help window closes at the next ›. A literal one in the prose (or a code span
    # holding one) would swallow the text after it.
    for name, text in sorted(files.items()):
        in_example = False
        for n, line in enumerate(text.split("\n"), 1):
            if in_example and (line == "" or line[0] in " \t"):
                continue
            in_example = FENCE_LINE_RE.match(line) is not None
            if not marks_balance(line):
                die("%s:%d: an unpaired inline mark (‹› «» ⟨⟩): %s" % (name, n, line))
    defined = {}
    for name, text in sorted(files.items()):
        for tag, _ in targets(text):
            if tag in defined and defined[tag] != name:
                die("the tag *%s* is defined in both %s and %s" % (tag, defined[tag], name))
            defined.setdefault(tag, name)
    missing = sorted(
        {(name, l) for name, text in files.items() for l in links(text) if l not in defined}
    )
    if missing:
        die(
            "links to tags no help file defines:\n  "
            + "\n  ".join("%s: |%s|" % m for m in missing[:40])
            + ("\n  (+%d more)" % (len(missing) - 40) if len(missing) > 40 else "")
        )

    for old in os.listdir(OUT_DIR):
        if old.endswith(".txt") and old not in files:
            os.remove(os.path.join(OUT_DIR, old))
    for name, text in files.items():
        G.write(os.path.join(OUT_DIR, name), text)
    tags = sorted(defined.items(), key=lambda kv: kv[0].encode())
    G.write(
        os.path.join(OUT_DIR, "tags"),
        "".join(
            "%s\t%s\t/*%s*\n" % (t, f, t.replace("\\", "\\\\").replace("/", "\\/")) for t, f in tags
        ),
    )
    print("  wrote %d help files and %d tags to %s" % (len(files), len(tags), os.path.relpath(OUT_DIR, G.REPO_ROOT)))


if __name__ == "__main__":
    main()
