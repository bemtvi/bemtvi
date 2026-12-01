// Focused verifier for `FocusGained` / `FocusLost` in the web client: the page's window
// `focus` / `blur` reach the wasm edit-host (`eh_focus`) and fire the autocmds, once per
// change. Drives the real wasm edit-host in headless Chromium.
//
//   node verify-focus.mjs
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { globSync } from "node:fs";

const here = fileURLToPath(new URL(".", import.meta.url));
const PORT = 8201;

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
  const page = await browser.newPage({ viewport: { width: 900, height: 600 } });
  page.on("pageerror", (e) => console.log("  [pageerror]", e.message));

  await page.goto(`http://localhost:${PORT}/web/index.html`);
  await page.waitForFunction(() => window.__bemtvi !== undefined, null, { timeout: 15000 });
  await page.evaluate(() => window.__bemtvi.ready);

  await page.evaluate(() => window.__bemtvi.execLua(
    "_G.seen = {}\n" +
    "btv.on('FocusGained', function() table.insert(_G.seen, 'gained') end)\n" +
    "btv.on('FocusLost', function() table.insert(_G.seen, 'lost') end)"));
  // A Lua string result arrives debug-formatted (`ok:String(Utf8String { s: Ok("…") })`).
  const lua = async (code) => {
    const raw = await page.evaluate((c) => window.__bemtvi.execLua(c).then((r) => String(r.result)), code);
    const m = /Ok\("(.*)"\)/.exec(raw);
    return m ? m[1] : raw;
  };
  const seen = () => lua("return table.concat(_G.seen, ',')");

  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await sleep(150);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await sleep(150);
  check("blur then focus fire FocusLost then FocusGained", (await seen()) === "lost,gained", await seen());

  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await sleep(150);
  check("a repeated focus fires nothing", (await seen()) === "lost,gained", await seen());

  // A handler's edit paints: the frame after the event shows it.
  await page.evaluate(() => window.__bemtvi.execLua(
    "btv.on('FocusLost', function() btv.buf.set_lines(0, 0, -1, false, { 'away' }) end)"));
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await sleep(200);
  const first = await lua("return btv.buf.lines(0, 0, 1)[1]");
  check("a FocusLost handler's edit lands", first === "away", first);

  // A `:sleep` holds focus reports like keys and clicks (the native run loop holds every
  // client message): the handler runs once the sleep ends, in order, not during it.
  await page.evaluate(() => window.__bemtvi.execLua("_G.seen = {}"));
  await page.evaluate(() => window.__bemtvi.feed(":sleep 1<CR>"));
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await sleep(300);
  check("a focus report during :sleep is held", (await seen()) === "", await seen());
  await sleep(1200);
  await page.evaluate(() => window.__bemtvi.feed("<Esc>"));
  await sleep(150);
  check("the held focus report fires once the sleep ends", (await seen()) === "gained", await seen());

  await browser.close();
} catch (e) {
  console.log("ERROR", e);
  failures++;
} finally {
  cleanup();
}
console.log(failures === 0 ? "\nALL PASS" : `\n${failures} FAILURE(S)`);
process.exit(failures === 0 ? 0 : 1);
