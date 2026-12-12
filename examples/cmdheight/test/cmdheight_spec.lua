-- The example's own test suite, in pure Lua against a real editor.
--
--   bemtvi --test-plugin examples/cmdheight
--
-- Drives the keys the notes in init.lua tell a reader to press. `t:cmdline_shown()`
-- is the view that sees the command row hide and come back; `t:screen()` (the
-- focused window's painted rows) shows that the text under it never moves.

local DIR = btv.utils.dirname(btv.utils.dirname(debug.getinfo(1, "S").source:sub(2)))

dofile(DIR .. "/init.lua")

local expect = btv.test.expect

--- Open the sample, re-reading it so each test starts from the same text.
local function open(t)
  t:cmd("e " .. DIR .. "/sample.txt")
  t:cmd("e!")
  t:feed("gg")
end

--- Wait (up to ~8s) for the message line to be empty.
local function wait_message_gone(t)
  t:wait_for(function()
    return t:message() == ""
  end, { tries = 80, interval = 100, message = "the message never left" })
end

btv.test.describe("examples/cmdheight", function()
  -- Neither a `btv.statusline` layout nor a recording is part of the baseline each
  -- case is restored to, so a case that fails partway must not leave them behind.
  btv.test.after_each(function(t)
    if btv.macro.recording() then
      t:feed("<Esc><F2>")
    end
    btv.statusline.setup({ format = true })
  end)

  btv.test.it("the config sets 'cmdheight' to 0", function(t)
    open(t)
    expect(btv.o.cmdheight).to_be(0)
  end)

  -- 1. "There is no command line at the bottom … one more line of text."
  btv.test.it("try-it 1 — the idle row is hidden and the window is a row taller", function(t)
    open(t)
    expect(t:cmdline_shown()).to_be(false)
    local tall = btv.win.height(0)
    t:cmd("set cmdheight=1")
    expect(btv.win.height(0)).to_be(tall - 1)
    expect(t:cmdline_shown()).to_be(true)
  end)

  -- 2. "Type `:` … Press `<Esc>`: it goes away, and the text above it never moved."
  btv.test.it("try-it 2 — `:` brings the command line up and Esc takes it down", function(t)
    open(t)
    local before = t:screen()
    t:feed(":")
    expect(t:cmdline_shown()).to_be(true)
    expect(t:cmdline()).to_be(":")
    expect(t:screen()).to_equal(before)
    t:feed("<Esc>")
    expect(t:cmdline_shown()).to_be(false)
    expect(t:screen()).to_equal(before)
  end)

  -- 3. "`:echo 'hello'<CR>` … for 5 seconds, then goes away by itself."
  btv.test.it("try-it 3 — a plain message leaves by itself", function(t)
    open(t)
    t:feed(":echo 'hello'<CR>")
    expect(t:message()).to_be("hello")
    expect(t:cmdline_shown()).to_be(true)
    -- Still up a second later: it is the 5-second timeout, not an instant one.
    t:sleep(1000)
    expect(t:message()).to_be("hello")
    wait_message_gone(t)
    expect(t:cmdline_shown()).to_be(false)
  end)

  btv.test.it("try-it 3 — `j` takes the message down at once", function(t)
    open(t)
    t:feed(":echo 'hello'<CR>")
    expect(t:message()).to_be("hello")
    t:feed("j")
    expect(t:message()).to_be("")
    expect(t:cmdline_shown()).to_be(false)
  end)

  -- 4. "`:nosuchcommand<CR>`. The E492 error stays past 5 seconds; it leaves with
  --    your next key."
  btv.test.it("try-it 4 — an error stays until the next key", function(t)
    open(t)
    t:feed(":nosuchcommand<CR>")
    expect(t:message()).to_contain("E492")
    t:sleep(5500)
    expect(t:message()).to_contain("E492")
    expect(t:cmdline_shown()).to_be(true)
    t:feed("j")
    expect(t:message()).to_be("")
  end)

  -- 5. "Type `2d` and stop. "2d" shows at the right of the status line."
  btv.test.it("try-it 5 — the pending keys show in the status line", function(t)
    open(t)
    t:feed("2d")
    expect(t:statusline()).to_contain("2d")
    expect(t:cmdline_shown()).to_be(false)
    t:feed("<Esc>")
    expect(t:statusline()).never.to_contain("2d")
  end)

  -- 6. "Press `<F2>a`. "recording @a" shows in the status line … `<F2>` stops it."
  btv.test.it("try-it 6 — the recording shows in the status line", function(t)
    open(t)
    t:feed("<F2>a")
    expect(t:statusline()).to_contain("recording @a")
    expect(t:message()).to_be("")
    t:feed("<F2>")
    expect(t:statusline()).never.to_contain("recording")
  end)

  -- 7. "`:SegmentLine` — … the `macro` and `showcmd` segments. Type `3`."
  btv.test.it("try-it 7 — a segment layout places showcmd and the recording", function(t)
    open(t)
    t:feed(":SegmentLine<CR>")
    t:feed("3")
    expect(t:statusline():find("3%s+%d+:%d+") ~= nil).to_be(true)
    t:feed("<Esc><F2>a")
    expect(t:statusline()).to_contain("recording @a")
    t:feed("<F2>")
  end)

  -- 8. "`:CmdheightToggle` — back to 1: the command row is reserved again."
  btv.test.it("try-it 8 — :CmdheightToggle goes back to a reserved row", function(t)
    open(t)
    local tall = btv.win.height(0)
    t:feed(":CmdheightToggle<CR>")
    expect(btv.o.cmdheight).to_be(1)
    expect(t:message()).to_contain("cmdheight=1")
    expect(t:cmdline_shown()).to_be(true)
    expect(btv.win.height(0)).to_be(tall - 1)
  end)
end)
