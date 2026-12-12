// Playwright verifier for `'cmdheight'` `0` in the browser client: the windows take
// the command row, the command line is painted over their bottom row only while it is
// in use (on an opaque background, at the same row as before), and a plain message
// leaves after the 5-second timeout. Drives the real wasm edit-host in headless
// Chromium. Companion to verify-msg-error.mjs.
//
//   node verify-cmdheight.mjs
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { globSync } from "node:fs";

const here = fileURLToPath(new URL(".", import.meta.url));
const PORT = 8101;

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

// Poll `fn` in the page until it returns a truthy value (or ~6s pass); returns it.
async function until(page, fn, arg) {
  for (let i = 0; i < 120; i++) {
    const v = await page.evaluate(fn, arg);
    if (v) return v;
    await sleep(50);
  }
  return await page.evaluate(fn, arg);
}

// The painted command-line row: its text, its top in px, its background, or null.
function cmdlineEl(page) {
  return page.evaluate(() => {
    const el = document.querySelector("#grid .cmdline:not(.showcmd)");
    if (!el) return null;
    return { text: el.textContent, top: el.style.top, bg: getComputedStyle(el).backgroundColor };
  });
}

const focusedHeight = () => {
  const w = (window.__bemtvi.frame()?.windows || []).find((x) => x.focused);
  return w?.rect?.height ?? null;
};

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

  // ---- 1. At the default 1 the row is reserved and painted ----
  // (After the first frame has landed: `ready` resolves before it paints.)
  await until(page, () => !!document.querySelector("#grid .cmdline:not(.showcmd)"));
  const before = await cmdlineEl(page);
  const h1 = await page.evaluate(focusedHeight);
  check("cmdheight=1: the command row is painted", before !== null, JSON.stringify(before));

  // ---- 2. :set ch=0 — the window grows by a row and the idle row is gone ----
  await page.evaluate(() => window.__bemtvi.feed(":set ch=0<CR>"));
  await until(page, () => window.__bemtvi.frame()?.cmdheight === 0);
  const h0 = await until(page, (h) => {
    const w = (window.__bemtvi.frame()?.windows || []).find((x) => x.focused);
    return w?.rect?.height === h + 1 ? w.rect.height : null;
  }, h1);
  check("cmdheight=0: the focused window is one row taller", h0 === h1 + 1, `before=${h1} after=${h0}`);
  const idle = await until(page, () => !document.querySelector("#grid .cmdline:not(.showcmd)"));
  check("cmdheight=0: no command row is painted while idle", idle === true);

  // ---- 3. A message is painted over the bottom row, opaque, at the same row ----
  await page.evaluate(() => window.__bemtvi.feed(":echo 'hello there'<CR>"));
  const msg = await until(page, () => {
    const el = document.querySelector("#grid .cmdline:not(.showcmd)");
    return el && el.textContent === "hello there"
      ? { top: el.style.top, bg: getComputedStyle(el).backgroundColor, overlay: el.classList.contains("overlay") }
      : null;
  });
  check("message: painted on the command row", !!msg, JSON.stringify(msg));
  check("message: same row as the reserved command line", msg && before && msg.top === before.top,
    `${msg?.top} vs ${before?.top}`);
  check("message: an opaque overlay", msg && msg.overlay && msg.bg !== "rgba(0, 0, 0, 0)", msg?.bg);

  // ---- 4. The plain message leaves after 5 seconds ----
  await sleep(5500);
  const gone = await until(page, () => !document.querySelector("#grid .cmdline:not(.showcmd)"));
  check("message: gone after the 5s timeout", gone === true);

  // ---- 5. `:` brings the row up; Esc takes it down ----
  await page.evaluate(() => window.__bemtvi.feed(":"));
  const colon = await until(page, () => {
    const el = document.querySelector("#grid .cmdline:not(.showcmd)");
    return el && el.textContent.startsWith(":") ? el.textContent : null;
  });
  check("`:` paints the command line", colon !== null, String(colon));
  await page.evaluate(() => window.__bemtvi.feed("<Esc>"));
  const down = await until(page, () => !document.querySelector("#grid .cmdline:not(.showcmd)"));
  check("Esc hides it again", down === true);

  await browser.close();
} catch (e) {
  console.log("FAIL  harness error:", e?.stack || e);
  failures++;
}

cleanup();
process.exit(failures ? 1 : 0);
