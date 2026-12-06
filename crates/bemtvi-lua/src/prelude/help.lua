-- btv.help — vim-style `:help`, built on the public `btv.*` surface like any plugin
-- (it was the `bemtvi-help` plugin until 2026-12; see
-- docs/plans/2026-12-04-builtin-help.md).
--
-- Help "registration" is by convention, exactly like neovim: any plugin that ships a
-- `doc/` directory is on the runtimepath, so `btv.runtime_file("doc/tags", true)` and
-- `btv.runtime_file("doc/*.txt", true)` find its docs. No plugin calls an API.
--
-- bemtvi's own help (the book's guide, manual, reference and API pages) is compiled
-- into the binary rather than on the runtimepath: `btv._builtin_doc(name)` hands out a
-- file's text, and the index files it under the virtual directory `bemtvi://doc`.
--
-- The pieces, in load order (each a local table, exposed as `btv.help._<name>` for the
-- specs that drive it):
--   util       the async runner and line splitting the others share
--   render     conceal vim's `>lua` … `<` fence markers before display
--   helptags   THE definition of a `*target*`, and `doc/tags` generation (`:helptags`)
--   index      the runtimepath tag index: scan, parse, merge, look up
--   highlight  the help buffer's extmark highlighting, incl. code-block tokens
--   window     the read-only help split (a `btv.view`)
--   tagstack   `<C-]>` / `<CR>` follow and `<C-t>` back
--   picker     the `help` picker source behind a bare `:help`
--
-- Loads after btv.lua (`btv.command`), picker.lua (`btv.picker.source`), view.lua
-- (`btv.view`) and api.lua (`btv.hl` / `btv.ns` / extmarks).

btv.help = {}

-- ----- util -------------------------------------------------------------------

local util = {}

-- The human-readable text of a rejection value (a promise rejects with either an
-- error table carrying `.message` or a plain string).
function util.errmsg(e)
  return tostring(type(e) == "table" and e.message or e)
end

-- Run an async body, surfacing any rejection as an error notification rather than an
-- unhandled promise error. Every entry point the user can trigger (`:help`, `K`, a
-- picker confirm, a tag jump) funnels through this, so a failure is always loud.
-- Returns the body's promise, already guarded.
function util.run(body)
  return btv.async(body)():catch(function(e)
    btv.notify("help: " .. util.errmsg(e), 4)
  end)
end

-- Split file text into display lines: no synthetic trailing blank from a final
-- newline, and no `\r` left behind by a CRLF checkout (a stray carriage return would
-- otherwise defeat every end-of-line match — the `>lua` fence, the right-aligned
-- heading tag — and show up as a control glyph on every row).
function util.split_lines(text)
  local out = {}
  local start = 1
  while true do
    local nl = text:find("\n", start, true)
    local stop = nl and nl - 1 or #text
    if not nl and stop < start then
      break -- a trailing newline: nothing after it
    end
    local line = text:sub(start, stop)
    if line:sub(-1) == "\r" then
      line = line:sub(1, -2)
    end
    out[#out + 1] = line
    if not nl then
      break
    end
    start = nl + 1
  end
  return out
end

-- The virtual directory the built-in help files are indexed under.
util.BUILTIN = "bemtvi://doc"

-- Read a help file: a built-in one from the binary, any other through `btv.fs`.
-- Promise of the text.
function util.read_doc(file)
  local name = file:match("^bemtvi://doc/(.+)$")
  if not name then
    return btv.fs.read_text(file)
  end
  local text = btv._builtin_doc(name)
  if not text then
    return btv.promise.reject("no built-in help file " .. name)
  end
  return btv.promise.resolve(text)
end

-- Strip leading and trailing whitespace.
function util.trim(s)
  return (s:gsub("^%s+", ""):gsub("%s+$", ""))
end

btv.help._util = util

-- ----- render -----------------------------------------------------------------
--
-- Vim marks a code example with a fence: a line ending in `>` (optionally `>lua`,
-- `>vim`, … — a language tag) opens it, and a line whose first column is `<` (or the
-- next line that starts in column 1) closes it. neovim conceals the markers; bemtvi
-- has no conceal, so they are rewritten out of the displayed text. Line COUNT is
-- preserved (only edits within a line, never a dropped one) so tag anchors and the
-- tag stack — which address the buffer by line/column — stay aligned.
--
-- The mirror of vim's `help.vim` region:
--   start  \%(^\| \)>[a-z0-9]*$      (`>` at BOL or after a space, then a language tag)
--   end    ^[^ \t]  (before it)  OR  ^<   (that `<` consumed)
-- Blank lines do NOT end a block (they stay inside it), matching vim.

local render = {}

-- The longest common leading substring of `a` and `b` (both leading-whitespace runs).
local function common_prefix(a, b)
  local n, max = 0, math.min(#a, #b)
  while n < max and a:byte(n + 1) == b:byte(n + 1) do
    n = n + 1
  end
  return a:sub(1, n)
end

-- If `line` is a code-fence START, return `(stripped, lang)` — the line with the
-- trailing `>`/`>lang` marker removed, plus the fence language (`"lua"` for `>lua`,
-- `""` for a bare `>`); otherwise nil. The marker is the last `>` followed only by
-- `[a-z0-9]` to the end of the line, provided that `>` sits at column 1 or just after
-- a space (vim's `\%(^\| \)` prefix). The preceding space is stripped with it.
function render.strip_start(line)
  local s = line:find(">[%l%d]*$")
  if not s then
    return nil
  end
  local lang = line:sub(s + 1) -- "" for a bare `>`
  if s == 1 then
    return "", lang -- a bare `>` / `>lua` line collapses to blank
  end
  if line:sub(s - 1, s - 1) == " " then
    return line:sub(1, s - 2), lang
  end
  return nil -- `>` mid-token (e.g. `a=>b`) is prose, not a fence
end

-- Prepare `raw` (the file split into lines) for display. Returns
--   { lines = <rendered lines>, code = { [row0] = true, … },
--     blocks = { { lang = <string>, first = <row0>, last = <row0> }, … } }
-- `code` flags the 0-based rows of fenced example content (the flat code highlight);
-- `blocks` describes each fenced example (its language and 0-based inclusive body-row
-- range) for the per-language token overlay. `#lines == #raw`.
function render.prepare(raw)
  local lines = {}
  local code = {}
  local blocks = {}
  local in_block = false
  local cur = nil -- the open block's { lang, first, last } (nil between blocks)
  -- Close the open block, recording it only if it had at least one body row.
  local function close()
    if cur and cur.first then
      blocks[#blocks + 1] = cur
    end
    cur = nil
  end
  local function mark_body(row)
    code[row] = true
    if cur then
      cur.first = cur.first or row
      cur.last = row
    end
  end
  -- Emit `line` as prose, opening a fence if it ends in one. Used for every row that
  -- is NOT example content: outside a block, the column-1 line that ends one, and the
  -- remainder of a `<` closing line (`<Then try: >lua` both closes and reopens).
  local function prose(i, line)
    local opened, lang = render.strip_start(line)
    lines[i] = opened or line
    in_block = opened ~= nil
    cur = in_block and { lang = lang } or nil
  end
  for i = 1, #raw do
    local line = raw[i]
    local row = i - 1
    if in_block then
      if line:sub(1, 1) == "<" then
        close()
        prose(i, line:sub(2))
      elseif line ~= "" and not line:find("^[ \t]") then
        close()
        prose(i, line)
      else
        lines[i] = line
        mark_body(row)
      end
    else
      prose(i, line)
    end
  end
  close() -- an unclosed block running to end-of-file

  -- Dedent each fenced block by its own common leading indentation (panvimdoc prefixes
  -- every `>` body line with 4 spaces), as a string prefix over the rows with content,
  -- so a block mixing tabs and spaces is left alone rather than shifted wrongly.
  for _, b in ipairs(blocks) do
    local prefix
    for row = b.first, b.last do
      local ws, rest = lines[row + 1]:match("^([ \t]*)(.*)$")
      if rest ~= "" then
        prefix = prefix and common_prefix(prefix, ws) or ws
        if prefix == "" then
          break
        end
      end
    end
    if prefix and prefix ~= "" then
      for row = b.first, b.last do
        lines[row + 1] = lines[row + 1]:sub(#prefix + 1)
      end
    end
  end

  local inline = render.inline_code(lines, code)
  return { lines = lines, code = code, blocks = blocks, inline = inline }
end

-- For a help file that declares inline-style marks of its own (bemtvi's built-in help
-- does, on a footer line: `bemtvi: inline-code=‹› bold=«» italic=⟨⟩`), hide the marks
-- from `lines` (in place), blank the declaration, and return the styled spans as
-- `{ [row0] = { { s, e, style }, … } }`: 1-based inclusive byte columns, style
-- `"code"`, `"bold"` or `"italic"`. Rows of a fenced block (`code`) are left alone.
-- Returns nil for a file without a declaration, which keeps vim's backtick rule.
-- The rules are `bemtvi_core::helpdoc`'s, shared with the picker preview.
function render.inline_code(lines, code)
  local shown, spans = btv._help_inline_marks(lines, code)
  if not shown then
    return nil
  end
  for i, line in ipairs(shown) do
    lines[i] = line
  end
  return spans
end

btv.help._render = render

-- ----- helptags ---------------------------------------------------------------
--
-- The ONE definition of what a help target is: the index derives tags with it, the
-- picker locates anchors with it, and the highlighter paints tag spans with it. It
-- mirrors vim's scanner (`helptags_one` in src/nvim/help.c):
--
--   1. A target is WHITESPACE-DELIMITED — the opening `*` at column 1 or after a
--      space/tab, the closing `*` followed by whitespace or end-of-line — and its body
--      may not contain a space, tab or `|`. Otherwise every inline mention (markdown
--      bold, a backticked `` `*targets*` ``, `int *p*`) would squat on a topic.
--   2. Targets inside a `>` CODE EXAMPLE are skipped.

local helptags = {}

-- Iterate the targets on ONE line as `tag, s, e` — the inner text, then the 1-based
-- inclusive byte offsets of the whole `*…*` run.
function helptags.line_targets(line)
  local i = 1
  return function()
    while true do
      local s = line:find("*", i, true)
      if not s then
        return nil
      end
      local e = line:find("*", s + 1, true)
      if not e then
        return nil
      end
      -- vim retries the pair search from the SECOND `*` of a rejected candidate, and
      -- from the one after it on a match.
      i = e
      if e > s + 1 then -- skip `*` and `**` (an empty body)
        local body = line:sub(s + 1, e - 1)
        local before = s == 1 or line:find("^[ \t]", s - 1) ~= nil
        local after = e == #line or line:find("^[ \t\r]", e + 1) ~= nil
        if before and after and not body:find("[ \t|]") then
          i = e + 1
          return body, s, e
        end
      end
    end
  end
end

-- Call `fn(tag, row)` for every target in `text`, in file order, with `row` its 1-based
-- line. Lines inside a `>` … code example are skipped (vim's `in_example` walk).
function helptags.each_target(text, fn)
  local in_example = false
  local row = 0
  for _, line in ipairs(util.split_lines(text)) do
    row = row + 1
    local example_body = in_example and (line == "" or line:find("^[ \t]") ~= nil)
    if not example_body then
      for tag in helptags.line_targets(line) do
        fn(tag, row)
      end
      in_example = render.strip_start(line) ~= nil
    end
  end
end

-- Every `*target*` in `text`, in file order (duplicates preserved for the caller).
function helptags.targets(text)
  local out = {}
  helptags.each_target(text, function(tag)
    out[#out + 1] = tag
  end)
  return out
end

-- Every target's anchor line in `text`, as tag -> 1-based row (first occurrence wins).
function helptags.target_rows(text)
  local rows = {}
  helptags.each_target(text, function(tag, row)
    if not rows[tag] then
      rows[tag] = row
    end
  end)
  return rows
end

-- Escape a tag for the `/…/` search address column (backslash and slash only, vim's
-- loose form).
local function esc(tag)
  return (tag:gsub("[\\/]", "\\%0"))
end

-- The unique doc/ directories on the runtimepath that ship help text — what
-- `:helptags ALL` regenerates. A dir with only a stale tags file is skipped.
function helptags.doc_dirs()
  local seen, out = {}, {}
  for _, p in ipairs(btv.runtime_file("doc/*.txt", true) or {}) do
    local dir = btv.utils.dirname(p)
    if not seen[dir] then
      seen[dir] = true
      out[#out + 1] = dir
    end
  end
  return out
end

-- Generate `dir/tags` from every `dir/*.txt`. Async. Returns
-- { count = <#tags>, dupes = { <tag>, … }, files = <#txt> }. A duplicate keeps the
-- first and is reported once by name.
function helptags.generate(dir)
  return btv.async(function()
    dir = dir:gsub("/+$", "") -- a trailing slash would write `dir//tags`
    local entries = btv.await(btv.fs.readdir(dir))
    local names = {}
    for _, e in ipairs(entries) do
      if e.type ~= "directory" and e.name:sub(-4) == ".txt" then
        names[#names + 1] = e.name
      end
    end
    table.sort(names)

    local seen = {} -- tag -> first file
    local reported = {} -- tag -> true (already in `dupes`)
    local dupes = {}
    local tags = {} -- { { tag, file }, … }
    for _, name in ipairs(names) do
      local text = btv.await(btv.fs.read_text(dir .. "/" .. name))
      for _, tag in ipairs(helptags.targets(text)) do
        if seen[tag] then
          if not reported[tag] then
            reported[tag] = true
            dupes[#dupes + 1] = tag
          end
        else
          seen[tag] = name
          tags[#tags + 1] = { tag, name }
        end
      end
    end
    -- vim writes the tags file sorted (it binary-searches it).
    table.sort(tags, function(a, b)
      return a[1] < b[1]
    end)

    local lines = {}
    for _, t in ipairs(tags) do
      lines[#lines + 1] = t[1] .. "\t" .. t[2] .. "\t/*" .. esc(t[1]) .. "*"
    end
    local body = #lines > 0 and (table.concat(lines, "\n") .. "\n") or ""
    btv.await(btv.fs.write(dir .. "/tags", body))
    return { count = #tags, dupes = dupes, files = #names }
  end)()
end

btv.help._helptags = helptags

-- ----- index ------------------------------------------------------------------
--
-- The parsed, merged index maps a tag -> { file = <doc path>, name = <tag> }; the
-- first occurrence in runtimepath order wins, matching vim's "first tags file".

local index = {}

-- The merged map, built lazily on first `:help` and cached. nil until built.
index._index = nil

-- The in-flight build promise, so racing callers (a `:help` and the picker opening
-- together) share ONE runtimepath scan. Cleared when the build settles.
local building = nil

-- Parse one tags file's text into `out` (tag -> entry), resolving each `file` column
-- against `dir`. Skips blank lines and `!_TAG_` pragmas; the first writer wins.
function index.parse_into(out, text, dir)
  for _, line in ipairs(util.split_lines(text)) do
    if line ~= "" and line:sub(1, 1) ~= "!" then
      local tag, file = line:match("^([^\t]+)\t([^\t]+)\t")
      if tag and file and not out[tag] then
        out[tag] = { file = dir .. "/" .. file, name = tag }
      end
    end
  end
  return out
end

-- Build an index from an explicit list of tags-file paths (promise of the map). An
-- unreadable tags file is skipped, so another plugin's docs still resolve.
function index.build_from(tag_files)
  return btv.async(function()
    local out = {}
    for _, tf in ipairs(tag_files or {}) do
      local ok, text = pcall(btv.await, btv.fs.read_text(tf))
      if ok and text then
        index.parse_into(out, text, btv.utils.dirname(tf))
      end
    end
    return out
  end)()
end

-- Index a single doc/ dir by scanning its `*.txt` for targets — no tags file needed.
-- Promise of a tag -> entry map (first occurrence within the dir wins).
function index.scan_dir(dir)
  return btv.async(function()
    local out = {}
    local entries = btv.await(btv.fs.readdir(dir))
    table.sort(entries, function(a, b)
      return a.name < b.name
    end)
    for _, e in ipairs(entries) do
      if e.type ~= "directory" and e.name:sub(-4) == ".txt" then
        local text = btv.await(btv.fs.read_text(dir .. "/" .. e.name))
        for _, tag in ipairs(helptags.targets(text)) do
          if not out[tag] then
            out[tag] = { file = dir .. "/" .. e.name, name = tag }
          end
        end
      end
    end
    return out
  end)()
end

-- Build (or rebuild) the index from the runtimepath, then cache it. `doc/tags` files
-- are the fast, authoritative source; a doc/ dir with `.txt` but no tags file is
-- scanned directly. A tag from a tags file wins over a derived one. The built-in help
-- merges last, so a plugin's or the user's own tag wins over bemtvi's, the way vim
-- puts `$VIMRUNTIME` after the user's directories.
function index.build()
  return btv.async(function()
    local out = {}
    local has_tags = {} -- dir -> true (a tags file already covered this dir)
    for _, tf in ipairs(btv.runtime_file("doc/tags", true) or {}) do
      local ok, text = pcall(btv.await, btv.fs.read_text(tf))
      if ok and text then
        local dir = btv.utils.dirname(tf)
        has_tags[dir] = true
        index.parse_into(out, text, dir)
      end
    end
    local seen_dir = {}
    for _, txt in ipairs(btv.runtime_file("doc/*.txt", true) or {}) do
      local dir = btv.utils.dirname(txt)
      if not has_tags[dir] and not seen_dir[dir] then
        seen_dir[dir] = true
        local derived = btv.await(index.scan_dir(dir))
        for tag, entry in pairs(derived) do
          if not out[tag] then
            out[tag] = entry
          end
        end
      end
    end
    local builtin = btv._builtin_doc("tags")
    if not builtin then
      error("the built-in help has no tags file: this build is missing runtime/doc", 0)
    end
    index.parse_into(out, builtin, util.BUILTIN)
    index._index = out
    return out
  end)()
end

-- Drop the cached index so the next `ensure()` rescans.
function index.invalidate()
  index._index = nil
  building = nil
end

-- The index, building it on first use (promise of the map). Concurrent callers share
-- the in-flight build; a failed build is not wedged in place, so the next call retries.
function index.ensure()
  return btv.async(function()
    if index._index then
      return index._index
    end
    if not building then
      building = index.build()
    end
    local ok, res = pcall(btv.await, building)
    building = nil
    if not ok then
      error(res, 0)
    end
    return res
  end)()
end

-- Resolve a topic to an entry: an exact tag first, then the best prefix match
-- (shortest tag, then lexicographic) so `:help btv.vi` finds `btv.view`.
function index.lookup(idx, topic)
  if idx[topic] then
    return idx[topic]
  end
  local best
  for tag, entry in pairs(idx) do
    if tag:sub(1, #topic) == topic then
      if not best or #tag < #best.name or (#tag == #best.name and tag < best.name) then
        best = entry
      end
    end
  end
  return best
end

btv.help._index = index

-- ----- highlight --------------------------------------------------------------
--
-- Help files are small, static and read-only, so every line is marked once per show
-- (clearing the namespace first) rather than through a live decoration provider.

local highlight = {}

highlight.ns = btv.ns.create("btv.help")

-- The paint generation. Every repaint bumps it; the async token overlay carries the
-- generation it started for, so spans resolved for a document that is no longer on
-- screen are dropped instead of painted over different text.
highlight._gen = 0

local function bump()
  highlight._gen = highlight._gen + 1
  return highlight._gen
end

-- Linked groups, so any colorscheme styles help for free.
btv.hl.define(0, "btvHelpHeadline", { link = "Title" }) -- section headings
btv.hl.define(0, "btvHelpDelim", { link = "Comment" }) -- ==== / ---- rules
btv.hl.define(0, "btvHelpTag", { link = "Label" }) -- *target*
btv.hl.define(0, "btvHelpLink", { link = "Identifier" }) -- |hot-link|
btv.hl.define(0, "btvHelpCode", { link = "String" }) -- `code`
btv.hl.define(0, "btvHelpCodeBlock", { link = "@markup.raw.block" }) -- example bg
btv.hl.define(0, "btvHelpBold", { bold = true }) -- «bold» in a marked file
btv.hl.define(0, "btvHelpItalic", { italic = true }) -- ⟨italic⟩ in a marked file

local function mark(buf, row, s, e, group)
  -- s/e are 1-based inclusive (string.find); extmark cols are 0-based, end exclusive.
  btv.buf.set_extmark(
    buf,
    highlight.ns,
    row,
    s - 1,
    { end_row = row, end_col = e, hl_group = group }
  )
end

local function scan(buf, row, line, pat, group)
  local i = 1
  while true do
    local s, e = line:find(pat, i)
    if not s then
      return
    end
    mark(buf, row, s, e, group)
    i = e + 1
  end
end

-- The group each inline style (`render.inline_code`) paints with.
local STYLE_GROUP = { code = "btvHelpCode", bold = "btvHelpBold", italic = "btvHelpItalic" }

-- Whether bytes `s`..`e` of a row overlap one of its inline code `spans`.
local function in_code(spans, s, e)
  for _, sp in ipairs(spans or {}) do
    if sp[3] == "code" and s <= sp[2] and e >= sp[1] then
      return true
    end
  end
  return false
end

-- Place all highlights for `lines` on `buf` (clearing the namespace first). `code` is
-- the set of 0-based fenced rows: they get the code-block highlight and skip the prose
-- scans. `inline` is the file's `‹code›` spans (`render.inline_code`), or nil for a
-- file that writes inline code with backticks. Tags and links inside a code span are
-- code, so they aren't marked. Returns the paint generation `apply_tokens` takes.
function highlight.apply(buf, lines, code, inline)
  code = code or {}
  local gen = bump()
  btv.buf.clear_namespace(buf, highlight.ns, 0, -1)
  for i, line in ipairs(lines) do
    local row = i - 1
    if code[row] then
      btv.buf.set_extmark(buf, highlight.ns, row, 0, { line_hl_group = "btvHelpCodeBlock" })
      if #line > 0 then
        mark(buf, row, 1, #line, "btvHelpCode")
      end
    else
      if line:find("^==+") or line:find("^%-%-%-+") then
        mark(buf, row, 1, #line, "btvHelpDelim")
      else
        -- A heading by vimdoc STRUCTURE, not an ALL-CAPS run: text at column 1 then a
        -- right-aligned *tag*, or an H3-style "TITLE ~". TOC entries end in `|link|`.
        local htext = line:match("^(%S.-)%s%s+%*[^\t]+%*%s*$") or line:match("^(%S.-) ~$")
        if htext then
          mark(buf, row, 1, #htext, "btvHelpHeadline")
        end
      end
      local spans = inline and inline[row]
      for _, s, e in helptags.line_targets(line) do
        if not in_code(spans, s, e) then
          mark(buf, row, s, e, "btvHelpTag")
        end
      end
      -- vim's hot link: no `"`, `*`, `|` or blank inside, and not after a backslash,
      -- nor glued to a word (`${1|a,b,c|}`, a snippet choice, isn't a link).
      local from = 1
      while true do
        local s, e = line:find('|[^|%s"*]+|', from)
        if not s then
          break
        end
        if (s == 1 or not line:sub(s - 1, s - 1):find("[\\%w_]")) and not in_code(spans, s, e) then
          mark(buf, row, s, e, "btvHelpLink")
        end
        from = e
      end
      if inline then
        for _, sp in ipairs(spans or {}) do
          mark(buf, row, sp[1], sp[2], STYLE_GROUP[sp[3]])
        end
      else
        scan(buf, row, line, "`[^`]+`", "btvHelpCode")
      end
    end
  end
  return gen
end

-- Above the flat `btvHelpCode` base (default extmark priority 4096), so a `>lua`
-- block's real tokens paint over the flat colour.
local TOKEN_PRIORITY = 4200

-- Overlay per-language token highlighting on each fenced block that names a language,
-- through `btv.treesitter.highlight`. A language with no grammar keeps the flat code
-- colour. Stops if a later repaint supersedes `gen`. Returns a promise.
function highlight.apply_tokens(buf, lines, blocks, gen)
  return btv.async(function()
    gen = gen or highlight._gen
    for _, b in ipairs(blocks or {}) do
      if b.lang and b.lang ~= "" and b.first then
        local body = {}
        for r = b.first, b.last do
          body[#body + 1] = lines[r + 1]
        end
        local spans = btv.await(btv.treesitter.highlight(b.lang, table.concat(body, "\n")))
        if gen ~= highlight._gen then
          return -- superseded while the highlight ran
        end
        for _, sp in ipairs(spans) do
          if sp.col_end > sp.col_start then
            btv.buf.set_extmark(buf, highlight.ns, b.first + sp.line, sp.col_start, {
              end_row = b.first + sp.line,
              end_col = sp.col_end,
              hl_group = "@" .. sp.group,
              priority = TOKEN_PRIORITY,
            })
          end
        end
      end
    end
  end)()
end

-- Apply to a view's buffer once it exists (the bufnr arrives through the mirror a
-- tick after the view is created). Base marks first, then the token overlay, off the
-- base paint. Returns a promise.
function highlight.apply_to_view(view, lines, code, blocks, inline)
  return btv.async(function()
    local claim = bump()
    local buf = view:bufnr()
      or btv.await(btv.wait_for(function()
        return view:bufnr()
      end, { tries = 100, interval = 5, message = "help buffer never appeared" }))
    if claim ~= highlight._gen then
      return
    end
    -- A file with inline marks is painted here in full. The buffer's own vimdoc
    -- tree-sitter highlight would read the backticks left in the shown text as code
    -- (`` `< and `> `` reads as one span), so it is off for such a file; a plain
    -- vimdoc file keeps it.
    btv.bo[buf].ts_highlight = inline == nil
    local gen = highlight.apply(buf, lines, code, inline)
    highlight.apply_tokens(buf, lines, blocks, gen):catch(function(e)
      btv.notify("help: code highlight failed: " .. util.errmsg(e), 3)
    end)
  end)()
end

btv.help._highlight = highlight

-- ----- window -----------------------------------------------------------------
--
-- The help buffer is a `btv.view`: read the target `.txt`, set its lines, mount it in a
-- split, and land on the tag's `*anchor*`. One view is reused across `:help` calls.

local window = {}

local view = nil -- the singleton help view handle
local current = nil -- the entry currently displayed (for the tag stack)

-- The 1-based line of the `*tag*` anchor in `lines`, or 1 if absent.
local function anchor_line(lines, tag)
  local needle = "*" .. tag .. "*"
  for i, l in ipairs(lines) do
    if l:find(needle, 1, true) then
      return i
    end
  end
  return 1
end

-- Open `entry` in the help split, at `line` if given (the tag stack restoring a
-- position), else at the tag's anchor. `col` (0-based) refines the column. Async.
function window.show(entry, line, col)
  return btv.async(function()
    local text = btv.await(util.read_doc(entry.file))
    local rendered = render.prepare(util.split_lines(text))
    local lines = rendered.lines
    -- `:bd` of the help buffer or `:q` of its window clears the handle's bufnr/winid
    -- behind our back: drop a dead handle, and decide mount vs focus from the LIVE winid.
    if view and not view:bufnr() then
      view = nil
      current = nil
    end
    if not view then
      view = btv.view.create({ name = "[Help]", filetype = "help" })
    end
    view:set_lines(lines)
    if view:winid() then
      view:focus()
    else
      view:mount({ split = "split" })
    end
    local target = line or anchor_line(lines, entry.name)
    view:set_cursor(target)
    if col and col > 0 and view:winid() then
      btv.cursor.set({ target, col }, view:winid())
    end
    current = entry
    highlight
      .apply_to_view(view, lines, rendered.code, rendered.blocks, rendered.inline)
      :catch(function(e)
        btv.notify("help: highlight failed: " .. util.errmsg(e), 4)
      end)
    return view
  end)()
end

-- The entry currently displayed (nil before the first show).
function window.current()
  return current
end

-- Close the help split (keeps the handle for reuse).
function window.close()
  if view then
    view:unmount()
  end
end

-- The help view's backing buffer number (nil before the first show).
function window.bufnr()
  return view and view:bufnr()
end

-- The help view's 1-based cursor line (nil while unfocused).
function window.line()
  return view and view:line()
end

-- Tear down the singleton so a test starts clean.
function window._reset()
  if view then
    view:close()
  end
  view = nil
  current = nil
end

btv.help._window = window

-- ----- tagstack ---------------------------------------------------------------
--
-- Plain Lua state, independent of the jumplist (a tag stack is its own concept in vim).

local tagstack = {}

local stack = {}

-- Vim's `'tagstack'` depth: past it the oldest entry drops.
local MAX_DEPTH = 20

-- The help tag at byte column `col` (0-based) in `line`: the inner text of a
-- `|link|` or `*target*` the cursor is within, else the run of non-space, non-`|`,
-- non-`*` characters around the cursor with trailing sentence punctuation trimmed.
-- nil on a separator.
function tagstack.tag_at(line, col)
  local c = col + 1 -- 1-based

  for _, d in ipairs({ "|", "*" }) do
    local i = 1
    while true do
      local s = line:find(d, i, true)
      if not s then
        break
      end
      local e = line:find(d, s + 1, true)
      if not e then
        break
      end
      if c >= s and c <= e then
        local inner = line:sub(s + 1, e - 1)
        if inner ~= "" and not inner:find("[%s|*]") then
          return inner
        end
      end
      i = e + 1
    end
  end

  local function sep(ch)
    return ch == "" or ch:find("[%s|*]") ~= nil
  end
  if c < 1 or c > #line or sep(line:sub(c, c)) then
    return nil
  end
  local lo, hi = c, c
  while lo > 1 and not sep(line:sub(lo - 1, lo - 1)) do
    lo = lo - 1
  end
  while hi < #line and not sep(line:sub(hi + 1, hi + 1)) do
    hi = hi + 1
  end
  local word = line:sub(lo, hi):gsub("[%.,;:%)%]]+$", "")
  return word ~= "" and word or nil
end

-- Follow the tag under the cursor: resolve it, push the current location, open it.
function tagstack.follow()
  return util.run(function()
    if not window.bufnr() then
      return
    end
    local pos = btv.cursor.get()
    local tag = tagstack.tag_at(btv.current_line(), pos[2])
    if not tag then
      btv.notify("help: no help tag under the cursor", 3)
      return
    end
    local entry = index.lookup(btv.await(index.ensure()), tag)
    if not entry then
      btv.notify('E149: Sorry, no help for "' .. tag .. '"', 4)
      return
    end
    local from = window.current()
    if from then
      stack[#stack + 1] = { entry = from, line = pos[1], col = pos[2] }
      if #stack > MAX_DEPTH then
        table.remove(stack, 1)
      end
    end
    btv.await(window.show(entry))
  end)
end

-- Pop the tag stack: return to where the last follow jumped from.
function tagstack.back()
  return util.run(function()
    local top = stack[#stack]
    if not top then
      btv.notify("help: tag stack empty", 3)
      return
    end
    stack[#stack] = nil
    btv.await(window.show(top.entry, top.line, top.col))
  end)
end

-- Clear the stack (tests).
function tagstack._reset()
  stack = {}
end

btv.help._tagstack = tagstack

-- ----- picker -----------------------------------------------------------------
--
-- Bare `:help` opens a picker over every known tag; `<CR>` opens the topic.

local picker = {}

-- Anchor rows memoized per help file for one index build (keyed on the index table's
-- identity, so a rebuild drops the cache).
local row_cache = { idx = nil, rows = {} }

local function rows_for(idx, file)
  if row_cache.idx ~= idx then
    row_cache = { idx = idx, rows = {} }
  end
  if not row_cache.rows[file] then
    local ok, text = pcall(btv.await, util.read_doc(file))
    row_cache.rows[file] = helptags.target_rows((ok and text) or "")
  end
  return row_cache.rows[file]
end

-- The topics a bare `:help` lists first, before every other tag: the built-in help's
-- chapters a newcomer wants, roughly in the order they'd read them. An empty query keeps
-- the order the source streams, so this is the picker's opening screen; typing ranks
-- every tag by the fuzzy match as usual. A tag the index lacks is skipped.
picker.STARTERS = {
  "bemtvi",
  "getting-started",
  "help",
  "modes",
  "moving",
  "changing",
  "insert",
  "undo-repeat",
  "files",
  "windows",
  "registers",
  "patterns",
  "picker",
  "configuration",
  "recommended-plugins",
  "options",
  "keys",
  "ex-commands",
  "differences",
}

-- Stream every known tag: `head` is the tag, the body its help file (the widget aligns
-- the file column); `path`/`row`/`col` drive the location preview. The beginner topics
-- (`STARTERS`) come first, then every other tag in sorted order.
function picker.items(ctx)
  return btv.async(function()
    local idx = btv.await(index.ensure())
    local tags, first = {}, {}
    for _, tag in ipairs(picker.STARTERS) do
      if idx[tag] and not first[tag] then
        first[tag] = true
        tags[#tags + 1] = tag
      end
    end
    local rest = {}
    for tag in pairs(idx) do
      if not first[tag] then
        rest[#rest + 1] = tag
      end
    end
    table.sort(rest)
    for _, tag in ipairs(rest) do
      tags[#tags + 1] = tag
    end
    for _, tag in ipairs(tags) do
      local entry = idx[tag]
      ctx.push({
        head = tag .. "  ",
        text = btv.utils.basename(entry.file) or entry.file,
        entry = entry,
        path = entry.file,
        row = rows_for(idx, entry.file)[tag] or 1,
        col = 1,
      })
    end
  end)()
end

-- Open the chosen topic in the help window.
function picker.confirm(item)
  util.run(function()
    btv.await(window.show(item.entry))
  end)
end

btv.picker.source({
  name = "help",
  items = picker.items,
  confirm = picker.confirm,
  title = "Help Topics",
  multiselect = false,
  preview = "location",
})

btv.help._picker = picker

-- ----- public surface ---------------------------------------------------------

-- How many clashing tags `:helptags` names before it switches to "(+N more)".
local DUPES_SHOWN = 10

-- Open the first of `candidates` that is a tag. When none is, open the topic picker
-- searching for the FIRST candidate, which is what the user typed or pointed at: the
-- fuzzy match puts the closest tags first, rather than this guessing one.
local function open_first(candidates)
  return util.run(function()
    local idx = btv.await(index.ensure())
    for _, topic in ipairs(candidates) do
      local entry = idx[topic]
      if entry then
        btv.await(window.show(entry))
        return true
      end
    end
    btv.picker.open("help", { query = candidates[1] })
    return false
  end)
end

-- `btv.help.open(topic)` -> a promise of whether a topic opened. What `:help {topic}`
-- runs.
--
-- When `topic` is a tag in the index of every `doc/` on the runtimepath and the
-- built-in help, shows it in the read-only help split, the cursor on its `*tag*`, and
-- resolves `true`. Otherwise opens the `help` topic picker with `topic` typed into its
-- prompt, so the closest tags lead, and resolves `false`. With no topic (`nil` or
-- `""`), opens the picker with an empty prompt.
function btv.help.open(topic)
  topic = topic and util.trim(topic) or ""
  if topic == "" then
    btv.picker.open("help")
    return btv.promise.resolve(false)
  end
  return open_first({ topic })
end

-- `btv.help.cword_candidates(word)` -> the topics `btv.help.keyword` tries for
-- `word`, in order: the token exactly as written, then with surrounding punctuation
-- trimmed.
--
-- Verbatim comes first because help tags carry punctuation of their own: an option is
-- tagged `'number'` and a key `CTRL-]`. The trimmed form then catches a tag caught in
-- prose punctuation, such as `(btv.view)` or a trailing full stop.
function btv.help.cword_candidates(word)
  local out = {}
  local trimmed = word:gsub("^[^%w_]+", ""):gsub("[^%w_]+$", "")
  for _, w in ipairs({ word, trimmed }) do
    if w ~= "" and w ~= out[1] then
      out[#out + 1] = w
    end
  end
  return out
end

-- `btv.help.keyword()` -> a promise of whether a topic opened. Help for the word under
-- the cursor: the `K` action, for a config that wants it.
--
-- It reads `<cWORD>` (help tags contain `.` and `-`, which `<cword>` stops at) and tries
-- the topics `btv.help.cword_candidates` lists. When neither is a tag, it opens the
-- topic picker searching for the word, as `btv.help.open` does. No word under the
-- cursor notifies and resolves `false`. bemtvi doesn't bind `K` to it; map it yourself:
--
-- ```lua
-- btv.keymap.set("n", "K", btv.help.keyword, { desc = "Help for the word under the cursor" })
-- ```
function btv.help.keyword()
  local candidates = btv.help.cword_candidates(btv.expand("<cWORD>") or "")
  if #candidates == 0 then
    btv.notify("help: no word under the cursor", 3)
    return btv.promise.resolve(false)
  end
  return open_first(candidates)
end

-- `btv.help.helptags(dir)` -> a promise of `{ dirs = n, count = n }`. Write a vim-style
-- `doc/tags` file from `doc/*.txt`: what `:helptags` runs.
--
-- `dir` is one `doc/` directory; `nil`, `""` or `"ALL"` regenerates every `doc/` on the
-- runtimepath. A duplicate tag keeps its first definition and is reported by name. A
-- tags file is optional (the index reads `.txt` directly when a `doc/` has none), so
-- this is for interop and startup speed.
function btv.help.helptags(dir)
  return util.run(function()
    dir = dir and util.trim(dir) or ""
    local dirs
    if dir == "" or dir:upper() == "ALL" then
      dirs = helptags.doc_dirs()
    else
      dirs = { dir }
    end
    local total = 0
    for _, d in ipairs(dirs) do
      local res = btv.await(helptags.generate(d))
      total = total + res.count
      if #res.dupes > 0 then
        local shown = { table.unpack(res.dupes, 1, math.min(#res.dupes, DUPES_SHOWN)) }
        local more = #res.dupes - #shown
        btv.notify(
          "helptags: duplicate tags in "
            .. d
            .. ": "
            .. table.concat(shown, ", ")
            .. (more > 0 and (" (+" .. more .. " more)") or ""),
          3
        )
      end
    end
    index.invalidate() -- the next :help must see the new tags
    btv.notify("helptags: wrote tags for " .. #dirs .. " dir(s), " .. total .. " tags")
    return { dirs = #dirs, count = total }
  end)
end

-- ----- commands and the help window's keys --------------------------------------

-- `:help` / `:h` (the core resolves every listed spelling to `help`) and `:helptags`.
btv.command("help", function(a)
  btv.help.open(a.args)
end, { desc = "Open help for {topic}, or the topic picker with none" })

btv.command("helptags", function(a)
  btv.help.helptags(a.args)
end, { desc = "Generate doc/tags from doc/*.txt ([dir] or ALL)" })

-- Buffer-local keys for the help window, in Normal and in the `modeless` layer (a
-- modeless session has no Normal mode; a read-only view takes keys only there).
btv.autocmd.create("FileType", {
  pattern = "help",
  callback = function()
    local modes = { "n", "modeless" }
    btv.keymap.set(modes, "q", function()
      window.close()
    end, { buffer = 0, desc = "Close help" })
    for _, lhs in ipairs({ "<C-]>", "<CR>" }) do
      btv.keymap.set(modes, lhs, function()
        tagstack.follow()
      end, { buffer = 0, desc = "Follow help tag" })
    end
    btv.keymap.set(modes, "<C-t>", function()
      tagstack.back()
    end, { buffer = 0, desc = "Back (help tag stack)" })
  end,
})
