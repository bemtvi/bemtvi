-- The writer vimdoc.py runs: the pinned panvimdoc (fetched into book/gen/.panvimdoc),
-- with bemtvi's changes on top.
--
-- * Inline styles are written with marks of their own, declared on a footer line
--   vimdoc.py adds (`bemtvi: inline-code=‹› bold=«» italic=⟨⟩`): ‹code›, «bold»,
--   ⟨italic⟩. bemtvi's help window hides the marks and styles what's between them.
--   vim's backticks can't delimit code that holds a backtick (`` `a ``, a fence).
-- * Lines wrap by the width the help window shows: characters, not bytes, and not the
--   hidden marks. panvimdoc counted bytes, so a mark or an em dash wrapped early.
-- * Tables are laid out here, by that same width. pandoc's plain writer counted every
--   mark as a column (cells misaligned once the marks are hidden), never fitted a wide
--   table to the page, and drew rules round some tables but not others.

local here = PANDOC_SCRIPT_FILE:match("^(.*)[/\\]") or "."
dofile(here .. "/.panvimdoc/scripts/panvimdoc.lua")

local WIDTH = 78
local MARKS = { "‹", "›", "«", "»", "⟨", "⟩" }
local CLOSE = { ["‹"] = "›", ["«"] = "»", ["⟨"] = "⟩" }

-- The width `s` takes on screen in the help window.
local function width(s)
  -- (Not a `[‹›«»⟨⟩]` class: a Lua pattern class holds bytes, not characters.)
  local n = utf8.len(s) or #s
  for _, m in ipairs(MARKS) do
    local _, k = s:gsub(m, "")
    n = n - k
  end
  return n
end

local function inlines(ils)
  local buff = {}
  for i = 1, #ils do
    local el = ils[i]
    buff[#buff + 1] = Writer[pandoc.utils.type(el)][el.tag](el)
  end
  return table.concat(buff)
end

-- Split `s` into words and pack them into lines of at most `limit` shown columns, the
-- way panvimdoc wraps a paragraph. A word wider than that (a URL, a path) is never
-- broken: it gets a line of its own and runs past the limit.
local function pack(s, limit)
  local t = {}
  local current_line = ""
  for word in s:gmatch("([^%s]+)") do
    if word:match("[.]") and #word == 1 then
      current_line = current_line .. word
    elseif #current_line > 0 and width(current_line) + 1 + width(word) > limit then
      table.insert(t, current_line)
      current_line = word
    elseif #current_line == 0 then
      current_line = word
    else
      current_line = current_line .. " " .. word
    end
  end
  table.insert(t, current_line)
  return t
end

-- Close the spans a wrapped line leaves open and reopen them on the next, so every line
-- pairs its own marks (the help window reads a line at a time). Inside code, only its
-- own close mark counts.
local function balance(lines)
  local open = {}
  for i, line in ipairs(lines) do
    local head = table.concat(open)
    local stack = { table.unpack(open) }
    for _, cp in utf8.codes(line) do
      local c = utf8.char(cp)
      local top = stack[#stack]
      if top == "‹" then
        if c == "›" then
          stack[#stack] = nil
        end
      elseif CLOSE[c] then
        stack[#stack + 1] = c
      elseif top and c == CLOSE[top] then
        stack[#stack] = nil
      end
    end
    local tail = {}
    for k = #stack, 1, -1 do
      tail[#tail + 1] = CLOSE[stack[k]]
    end
    lines[i] = head .. line .. table.concat(tail)
    open = stack
  end
  return lines
end

Writer.Block.Para = function(el)
  return table.concat(balance(pack(inlines(el.content), WIDTH)), "\n") .. "\n\n"
end

-- A tight list's item is a Plain block, which panvimdoc never wrapped, so a long item
-- ran on as one line. It wraps here too, short of the list's 4-column indent.
Writer.Block.Plain = function(el)
  return table.concat(balance(pack(inlines(el.content), WIDTH - 4)), "\n")
end

-- Inline code is ‹code›. panvimdoc's one special case stays: an inline `:h tag` is the
-- link |tag|.
Writer.Inline.Code = function(el)
  local content = pandoc.utils.stringify(el)
  local tag = content:match("^:h %s*([^%s]+)")
  if tag then
    return "|" .. tag .. "|"
  end
  return "‹" .. content .. "›"
end

-- Bold is «bold» and italics ⟨italic⟩. panvimdoc wrote `**bold**` and `_italic_`, and
-- through `stringify`, which dropped any code inside; this keeps nested inlines.
Writer.Inline.Strong = function(el)
  return "«" .. inlines(el.content) .. "»"
end

Writer.Inline.Emph = function(el)
  return "⟨" .. inlines(el.content) .. "⟩"
end

-- ----- tables -------------------------------------------------------------------

-- A cell's text on one line: its blocks' inlines, joined by spaces.
local function cell_text(blocks)
  local parts = {}
  for _, b in ipairs(blocks) do
    if b.content and type(b.content) == "table" and b.tag ~= "BulletList" then
      parts[#parts + 1] = inlines(b.content)
    else
      parts[#parts + 1] = (Writer[pandoc.utils.type(b)][b.tag](b):gsub("%s+", " "))
    end
  end
  return (table.concat(parts, " "):gsub("^%s+", ""):gsub("%s+$", ""))
end

-- The widest word in `s`: the narrowest a column holding it can be.
local function widest_word(s)
  local w = 0
  for word in s:gmatch("[^%s]+") do
    w = math.max(w, width(word))
  end
  return w
end

-- Column widths for `rows` (lists of cell texts) inside `room` columns: each column's
-- natural width when they all fit, else its widest word plus a share of what's left,
-- in proportion to how much more it wants. A word is never broken, so a column holding
-- a long one (a URL, a path) can take the table past `room`.
local function column_widths(rows, ncols, room)
  local natural, least = {}, {}
  for c = 1, ncols do
    natural[c], least[c] = 1, 1
    for _, row in ipairs(rows) do
      local text = row[c] or ""
      natural[c] = math.max(natural[c], width(text))
      least[c] = math.max(least[c], widest_word(text))
    end
  end
  local total = 0
  for c = 1, ncols do
    total = total + natural[c]
  end
  if total <= room then
    return natural
  end
  local spare, want = room, 0
  for c = 1, ncols do
    spare = spare - least[c]
    want = want + (natural[c] - least[c])
  end
  local widths = {}
  for c = 1, ncols do
    local extra = 0
    if spare > 0 and want > 0 then
      extra = math.floor(spare * (natural[c] - least[c]) / want)
    end
    widths[c] = least[c] + extra
  end
  return widths
end

local function pad(s, w, align)
  local gap = math.max(0, w - width(s))
  if align == "AlignRight" then
    return string.rep(" ", gap) .. s
  elseif align == "AlignCenter" then
    local left = gap // 2
    return string.rep(" ", left) .. s .. string.rep(" ", gap - left)
  end
  return s .. string.rep(" ", gap)
end

Writer.Block.Table = function(el)
  local st = pandoc.utils.to_simple_table(el)
  local ncols = #st.aligns
  local indent, sep = "  ", " "
  local header = {}
  local has_header = false
  for c = 1, ncols do
    header[c] = cell_text(st.headers[c] or {})
    has_header = has_header or header[c] ~= ""
  end
  local body = {}
  for _, r in ipairs(st.rows) do
    local row = {}
    for c = 1, ncols do
      row[c] = cell_text(r[c] or {})
    end
    body[#body + 1] = row
  end
  local all = { table.unpack(body) }
  if has_header then
    table.insert(all, 1, header)
  end
  local room = WIDTH - #indent - #sep * (ncols - 1)
  local widths = column_widths(all, ncols, room)

  -- Every cell wrapped to its column, its marks paired on each of its lines.
  local function layout(row)
    local cells, height = {}, 1
    for c = 1, ncols do
      cells[c] = balance(pack(row[c], widths[c]))
      height = math.max(height, #cells[c])
    end
    local out = {}
    for k = 1, height do
      local parts = {}
      for c = 1, ncols do
        parts[c] = pad(cells[c][k] or "", widths[c], st.aligns[c])
      end
      out[#out + 1] = (indent .. table.concat(parts, sep)):gsub("%s+$", "")
    end
    return out, height
  end

  local rows, multiline = {}, false
  for _, row in ipairs(body) do
    local lines, height = layout(row)
    rows[#rows + 1] = lines
    multiline = multiline or height > 1
  end

  local total = 0
  for c = 1, ncols do
    total = total + widths[c]
  end
  total = total + #sep * (ncols - 1)
  local rule = indent .. string.rep("-", total)
  local out = { rule }
  if has_header then
    for _, line in ipairs((layout(header))) do
      out[#out + 1] = line
    end
    local under = {}
    for c = 1, ncols do
      under[c] = string.rep("-", widths[c])
    end
    out[#out + 1] = indent .. table.concat(under, sep)
  end
  for i, lines in ipairs(rows) do
    -- A table whose rows wrap separates them with a blank line, so a row's lines read
    -- as one row.
    if multiline and i > 1 then
      out[#out + 1] = ""
    end
    for _, line in ipairs(lines) do
      out[#out + 1] = line
    end
  end
  out[#out + 1] = rule
  return table.concat(out, "\n") .. "\n\n"
end
