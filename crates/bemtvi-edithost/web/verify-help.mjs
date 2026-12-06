// Playwright verifier for the built-in `:help` in the browser. bemtvi's help (the
// book's pages as vim help) is compiled into the edit-host, so a serverless browser
// session with nothing on its runtimepath answers `:help` exactly as a native one does:
// the topic opens on its tag, a link follows, and the topic picker lists every tag.
//
//   node verify-help.mjs
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { globSync } from "node:fs";

const here = fileURLToPath(new URL(".", import.meta.url));
const PORT = 8202;

function chromiumPath() {
  if (process.env.PW_CHROMIUM) return process.env.PW_CHROMIUM;
  const home = process.env.HOME || "";
  const found = globSync(`${home}/.cache/ms-playwright/chromium-*/chrome-linux*/chrome`).sort();
  return found.length ? found[found.length - 1] : undefined;
}

let failures = 0;
function check(label, ok, detail) {
  console.log(`${ok ? "PASS" : "FAIL"}  ${label}`);
  if (!ok) { if (detail !== undefined) console.log(`        ${detail}`); failures++; }
}

const srv = spawn(process.execPath, [`${here}serve.mjs`, String(PORT)], { stdio: "inherit" });
const cleanup = () => { try { srv.kill(); } catch {} };
process.on("exit", cleanup);

try {
  for (let i = 0; i < 50; i++) {
    try { await fetch(`http://localhost:${PORT}/web/index.html`); break; } catch { await sleep(100); }
  }
  const browser = await chromium.launch({ executablePath: chromiumPath() });
  const page = await browser.newPage();
  page.on("pageerror", (e) => console.log("  [pageerror]", e.message));
  await page.goto(`http://localhost:${PORT}/web/index.html`);
  await page.waitForFunction(() => window.__bemtvi !== undefined, null, { timeout: 15000 });
  await page.evaluate(() => window.__bemtvi.ready);

  const lua = (code) => page.evaluate((c) => window.__bemtvi.execLua(c).then((r) => r.result), code);
  // Poll a Lua expression until it returns a truthy string, or give up.
  async function until(code, tries = 100) {
    let last;
    for (let i = 0; i < tries; i++) {
      last = await lua(code);
      if (last && last !== "nil" && last !== false) return last;
      await sleep(50);
    }
    return last;
  }

  // 1. An option topic opens the built-in options page on its tag.
  await lua("btv.cmd(\"help 'scrolloff'\")");
  const opt = await until(
    "return btv.bo.filetype == 'help' and btv.current_line():find(\"*'scrolloff'*\", 1, true) and btv.current_line() or nil");
  check(":help 'scrolloff' opens the built-in options page on its tag",
    typeof opt === "string" && opt.includes("*'scrolloff'*"), `line=${JSON.stringify(opt)}`);

  // 2. An API function, a command by its abbreviation, and a manual section.
  for (const [topic, tag] of [["btv.buf.lines()", "*btv.buf.lines()*"], [":s", "*:s*"],
                              ["looking-up-a-topic", "*looking-up-a-topic*"]]) {
    await lua(`btv.cmd(${JSON.stringify("help " + topic)})`);
    const got = await until(
      `return btv.current_line():find(${JSON.stringify(tag)}, 1, true) and btv.current_line() or nil`);
    check(`:help ${topic} lands on ${tag}`, typeof got === "string", `line=${JSON.stringify(got)}`);
  }

  // 3. <C-]> on a link follows it: the contents page links every chapter.
  await lua("btv.cmd('help bemtvi')");
  await until("return btv.current_line():find('*bemtvi*', 1, true) and 'y' or nil");
  await lua(
    "local w = btv.win.current(); local ls = btv.buf.lines(0, 0, -1); " +
    "for i, l in ipairs(ls) do if l:find('|help|', 1, true) then " +
    "btv.cursor.set({ i, l:find('|help|', 1, true) }, w) break end end");
  await page.evaluate(() => window.__bemtvi.feed("<C-]>"));
  const followed = await until("return btv.current_line():find('*help*', 1, true) and btv.current_line() or nil");
  check("<C-]> on |help| follows the link", typeof followed === "string", `line=${JSON.stringify(followed)}`);

  // 4. The topic picker lists the built-in tags.
  await lua("btv.cmd('help')");
  const count = await until("return btv._picker and #btv._picker.items > 1000 and tostring(#btv._picker.items) or nil");
  const n = Math.max(0, ...(String(count).match(/\d+/g) || []).map(Number));
  check("bare :help opens a picker over the built-in tags", n > 1000, `items=${JSON.stringify(count)}`);
  await page.evaluate(() => window.__bemtvi.feed("<Esc>"));

  await browser.close();
} finally {
  cleanup();
}

console.log(failures === 0
  ? "\nALL PASS — the built-in :help works in the browser (topics, links, the picker)"
  : `\n${failures} FAILED`);
process.exit(failures === 0 ? 0 : 1);
