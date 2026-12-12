-- ~~~ bemtvi 'cmdheight' = 0: a command line that is there only while you use it ~~~
--
-- Run it (from the repo root) against the sample buffer:
--
--     BEMTVI_CONFIG=examples/cmdheight \
--       cargo run -p bemtvi -- examples/cmdheight/sample.txt
--
-- At the default 'cmdheight' of 1 the last screen row always belongs to the command
-- line, even when it shows nothing. At 0 the windows get that row too, and the
-- command line is drawn over the bottom row only while it is in use: a `:` / `/` /
-- `?` line, a prompt, a message. It is drawn on top rather than making room, so the
-- text doesn't jump when it appears (here it covers the status line; see :help
-- 'cmdheight' for windows drawn without one).
--
-- A message comes down at the next key you press; a plain one (not an error or a
-- warning) also comes down by itself after 5 seconds. The two things the idle row used to show,
-- the partly typed command ('showcmd') and `recording @a`, move to the status line.

btv.o.cmdheight = 0

--------------------------------------------------------------------------------
-- :CmdheightToggle — flip between 0 and 1, to compare the two.
--------------------------------------------------------------------------------
btv.command("CmdheightToggle", function()
  btv.o.cmdheight = btv.o.cmdheight == 0 and 1 or 0
  btv.notify("cmdheight=" .. btv.o.cmdheight)
end)

--------------------------------------------------------------------------------
-- :SegmentLine — swap the built-in status line for a `btv.statusline` layout that
-- places the two by hand: the `showcmd` segment (the partly typed command) and the
-- `macro` segment (`recording @a`). A `'statusline'` format string can do the same
-- with `%S` for the partly typed command.
--------------------------------------------------------------------------------
btv.command("SegmentLine", function()
  btv.statusline.setup({
    left = { "mode", "filename", "modified" },
    right = { "macro", "showcmd", "location" },
  })
  btv.notify("status line: mode filename modified | macro showcmd location")
end)

--------------------------------------------------------------------------------
-- Try it:
--
-- 1. There is no command line at the bottom: the status line is on the last row,
--    and the window shows one more line of text than it would at 'cmdheight' 1.
--
-- 2. Type `:`. The command line appears over the bottom row (over the status line).
--    Press `<Esc>`: it goes away, and the text above it never moved.
--
-- 3. Type `:echo 'hello'<CR>`. "hello" shows on the bottom row for 5 seconds, then
--    goes away by itself. Do it again and press `j` before the 5 seconds are up: the
--    key takes it down at once.
--
-- 4. Type `:nosuchcommand<CR>`. The E492 error stays past 5 seconds; it leaves
--    with your next key (try `j`).
--
-- 5. Type `2d` and stop. "2d" shows at the right of the status line, where the
--    hidden row can't show it. `<Esc>` cancels it.
--
-- 6. Press `<F2>a`. "recording @a" shows in the status line while the macro
--    records. `<F2>` stops it.
--
-- 7. `:SegmentLine` — the same two, placed by a `btv.statusline` layout with the
--    `macro` and `showcmd` segments. Type `3` to see it at the right.
--
-- 8. `:CmdheightToggle` — back to 1: the command row is reserved again, the status
--    line moves up a row, and messages no longer time out.
