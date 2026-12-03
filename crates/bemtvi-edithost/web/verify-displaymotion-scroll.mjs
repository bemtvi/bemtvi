// `'displaymotion'` scrolling in the real wasm edit-host and DOM renderer: with it on, a
// wrapped line scrolls a screen row at a time (the view can open partway through it),
// and a page scroll inside a line taller than the window SLIDES from the row it was on
// to the row it settles on, instead of snapping. A partial top row carries `<<<`.
//
//   node verify-displaymotion-scroll.mjs
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { globSync } from "node:fs";

const here = fileURLToPath(new URL(".", import.meta.url));
const PORT = 8198;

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
process.on("exit", () => { try { srv.kill(); } catch {} });

try {
  for (let i = 0; i < 50; i++) {
    try { await fetch(`http://localhost:${PORT}/web/index.html`); break; } catch { await sleep(100); }
  }
  const browser = await chromium.launch({ executablePath: chromiumPath() });
  const page = await browser.newPage();
  page.on("pageerror", (e) => { console.log("  [pageerror]", e.message); failures++; });

  await page.goto(`http://localhost:${PORT}/web/index.html`);
  await page.waitForFunction(() => window.__bemtvi !== undefined, null, { timeout: 15000 });
  await page.evaluate(() => window.__bemtvi.ready);
  const lua = (code) => page.evaluate((c) => window.__bemtvi.execLua(c).then((r) => r.result), code);
  const feed = async (keys) => { await page.evaluate((k) => window.__bemtvi.feed(k), keys); await sleep(150); };
  // The focused window's first painted text row (the settled frame, no slide).
  const winRows = () => page.evaluate(() => {
    const win = document.querySelector(".win");
    return win ? [...win.querySelectorAll(".row")].map((r) => r.textContent) : [];
  });
  const topRow = async () => (await winRows())[0] || "";

  // One line of 120 rows, each 80 cells opening with its row number, then a short one.
  await lua(`local rows = {}
    for i = 0, 119 do rows[#rows + 1] = string.format("r%03d", i) .. string.rep(".", 76) end
    btv.buf.set_lines(0, 0, -1, false, { table.concat(rows), "after" })`);
  await feed(":set nonumber norelativenumber wrap displaymotion<CR>gg0");
  await sleep(300);
  check("the window opens on the line's first row", (await topRow()).includes("r000"), await topRow());

  // (The browser window's width, not 80, decides where the line wraps.)
  const second = (await winRows())[1];
  await feed("<C-e>");
  await sleep(300);
  // The old second row is now the top, under the `<<<` that marks a partial top.
  const top = await topRow();
  check("<C-e> scrolls one screen row: the old second row is now the top, marked <<<",
    top.startsWith("<<<") && top.slice(3) === second.slice(3), `${top} vs ${second}`);

  // <C-d> inside the line: watch the band strip for the slide, sampling its offset.
  const samples = await page.evaluate(() => new Promise((resolve) => {
    const seen = [];
    const t0 = performance.now();
    const tick = () => {
      const strip = document.querySelector(".scroll-band");
      if (strip) {
        const m = /translate3d\(0px?, (-?[\d.]+)px/.exec(strip.style.transform || "");
        seen.push(m ? Number(m[1]) : null);
      }
      if (performance.now() - t0 < 900) requestAnimationFrame(tick); else resolve(seen);
    };
    requestAnimationFrame(tick);
    window.__bemtvi.feed("<C-d>");
  }));
  const offsets = samples.filter((v) => v !== null);
  check("<C-d> inside a tall line slides (a band strip animates)", offsets.length >= 2,
    JSON.stringify(samples.slice(0, 12)));
  const distinct = new Set(offsets.map((v) => Math.round(v))).size;
  check("the slide passes through intermediate offsets", distinct >= 3, JSON.stringify(offsets.slice(0, 12)));
  await sleep(300);
  const settled = await topRow();
  check("it settles partway through the line, not past it",
    settled !== second && /r\d\d\d/.test(settled) && !settled.includes("after"), settled);

  await browser.close();
} catch (e) {
  console.log("FAIL  threw:", e && e.stack ? e.stack : e);
  failures++;
}
console.log(failures === 0 ? "\nall checks passed" : `\n${failures} check(s) failed`);
process.exit(failures === 0 ? 0 : 1);
