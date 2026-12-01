// Playwright verifier for the browser edit-host's `btv.git` leg
// (docs/plans/2026-07-24-native-git-gix.md) against a REAL `bemtvi --daemon --listen` over
// WebTransport. A browser `btv.git.*` op has no in-browser git engine — the op crosses the wire
// to the daemon as one `git_op` request, runs there through `bemtvi_git::run_git_job` against the
// real repo, and its typed result returns and resolves the op's promise in the tick. The browser
// twin of the native off-tick `btv.git` actor leg.
//
// Faithfulness (not a no-op — the daemon repo exists ONLY on the daemon's disk):
//   (1) btv.git.head returns the daemon repo's branch (main);
//   (2) btv.git.show returns a file's HEAD blob from the daemon's object store, NOT the edited
//       working-tree content, proving it read git objects over the wire;
//   (3) btv.git.discover on a non-repo path REJECTS with err.code == "ENOREPO";
//   (4) btv.git.clone (a Phase-2 MUTATION verb) runs daemon-side over the wire and lands a real
//       worktree on the daemon's disk with the committed HEAD content — proving the mutation
//       verbs ride the same git_op leg as the reads;
//   (5) btv.git.status carries its `ignored` OPT-IN over the wire — off, no `!!` entries; on, the
//       ignored file and the collapsed ignored directory both arrive;
//   (9) btv.git.blame and btv.git.commit return the daemon's history over the wire;
//  (10) btv.git.show's merge_base flag reaches the daemon;
//  (11) btv.git.diff_file's `binary` flag (from disk and from sent text) and btv.git.blame's
//       `previous_file` (a rename's source; nil for the adding commit) cross the wire.
//  (12) btv.git.diff_file's `untracked` flag, and a path inside .git rejecting ENOREPO.
//
// Prereqs: ./build.sh (dist/eh.mjs + eh.wasm + vendor/msgpack), `cargo build -p bemtvi`
// (target/debug/bemtvi), a Chromium for Playwright, and `git` on PATH. Run: node verify-git-op.mjs
import { chromium } from "playwright";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { globSync, mkdtempSync, writeFileSync, mkdirSync, existsSync, readFileSync, utimesSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { APPROVALS_KEY, approvalEntry, daemonIdentity } from "./daemon-trust.mjs";

const here = fileURLToPath(new URL(".", import.meta.url));
const PORT = 8143;
const BEMTVI = process.env.BEMTVI_BIN || `${here}../../../target/debug/bemtvi`;

function chromiumPath() {
  if (process.env.PW_CHROMIUM) return process.env.PW_CHROMIUM;
  const home = process.env.HOME || "";
  const found = globSync(`${home}/.cache/ms-playwright/chromium-*/chrome-linux*/chrome`).sort();
  return found.length ? found[found.length - 1] : undefined;
}

let failures = 0;
function check(label, ok, detail) {
  console.log(`${ok ? "PASS" : "FAIL"}  ${label}`);
  if (!ok) {
    if (detail !== undefined) console.log(`        ${detail}`);
    failures++;
  }
}

async function until(page, fn, pred, ms = 8000) {
  const start = Date.now();
  for (;;) {
    const v = await page.evaluate(fn);
    if (pred(v)) return v;
    if (Date.now() - start > ms) return v;
    await sleep(40);
  }
}
const luaResult = (page, code) =>
  page.evaluate((c) => window.__bemtvi.execLua(c).then((r) => r.result), code);

// `git` is required to build the fixture (the editor itself never shells out to git).
if (spawnSync("git", ["--version"]).status !== 0) {
  console.log("skip: git not on PATH");
  process.exit(0);
}
function git(cwd, args) {
  const r = spawnSync("git", args, {
    cwd,
    env: {
      ...process.env,
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_SYSTEM: "/dev/null",
      GIT_AUTHOR_NAME: "bemtvi test",
      GIT_AUTHOR_EMAIL: "test@bemtvi",
      GIT_COMMITTER_NAME: "bemtvi test",
      GIT_COMMITTER_EMAIL: "test@bemtvi",
    },
  });
  if (r.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${r.stderr}`);
}

// ── The daemon's repo (real disk; the browser queries it OVER THE WIRE) ──────────────────────
const root = mkdtempSync(join(tmpdir(), "bemtvi-gitop-"));
git(root, ["init", "-q", "-b", "main"]);
const trackedFile = join(root, "file.txt");
writeFileSync(trackedFile, "a\nb\nc\n");
git(root, ["add", "-A"]);
git(root, ["commit", "-q", "-m", "initial"]);
// A branch that forks at "initial" and changes file.txt, for `show { merge_base }`: its
// merge base with main is "initial" (a b c), its own version "SIDE".
git(root, ["checkout", "-q", "-b", "side"]);
writeFileSync(trackedFile, "SIDE\n");
git(root, ["commit", "-q", "-am", "side"]);
git(root, ["checkout", "-q", "main"]);
// Diverge the working tree from HEAD so `show` proving it read the object store is meaningful.
writeFileSync(trackedFile, "EDITED-IN-WORKTREE\n");
// A committed .gitignore plus an ignored file + a wholly-ignored directory, for the
// `status { ignored = true }` check: the flag is a field on the status job, so this proves the
// wire carries it (without it the daemon walks with ignored pruned and reports neither).
writeFileSync(join(root, ".gitignore"), "*.log\nbuild\n");
git(root, ["add", ".gitignore"]);
git(root, ["commit", "-q", "-m", "ignore"]);
writeFileSync(join(root, "noise.log"), "noise\n");
mkdirSync(join(root, "build"), { recursive: true });
writeFileSync(join(root, "build", "a.o"), "x");
writeFileSync(join(root, "build", "b.o"), "x");
// A second repo for (11): a binary file changed in the worktree, and a file renamed (with an
// edit) in its second commit, so blame has a run whose `previous_file` is the old name.
const repo2 = mkdtempSync(join(tmpdir(), "bemtvi-gitop2-"));
git(repo2, ["init", "-q", "-b", "main"]);
const longLines = Array.from({ length: 10 }, (_, i) => `line number ${i + 1} of the file`);
writeFileSync(join(repo2, "a.txt"), longLines.join("\n") + "\n");
writeFileSync(join(repo2, "bin.dat"), Buffer.from("head\0one\n"));
git(repo2, ["add", "-A"]);
git(repo2, ["commit", "-q", "-m", "one"]);
git(repo2, ["mv", "a.txt", "b.txt"]);
writeFileSync(join(repo2, "b.txt"), longLines.map((l, i) => (i === 1 ? "renamed here" : l)).join("\n") + "\n");
git(repo2, ["add", "-A"]);
git(repo2, ["commit", "-q", "-m", "two"]);
writeFileSync(join(repo2, "bin.dat"), Buffer.from("head\0two\nthree\n"));
// (12): an untracked file, and the repo's own .git/config.
writeFileSync(join(repo2, "new.txt"), "fresh\n");
// A non-repo directory (outside the repo) for the ENOREPO reject.
const noRepo = mkdtempSync(join(tmpdir(), "bemtvi-norepo-"));
// A fresh (non-existent) destination the browser will clone the daemon repo INTO, over the
// wire — the clone runs daemon-side, so it lands on the daemon's disk (this process's disk).
const cloneDir = join(mkdtempSync(join(tmpdir(), "bemtvi-gitclone-")), "cloned");

// ── Spawn the real daemon (cwd = the repo) ───────────────────────────────────────────────────
const daemon = spawn(BEMTVI, ["--daemon", "--listen", "127.0.0.1:0"], { cwd: root, stdio: ["ignore", "pipe", "pipe"] });
let uri = null;
let daemonOut = "";
daemon.stdout.on("data", (d) => {
  daemonOut += d.toString();
  const m = daemonOut.match(/bemtvi:\/\/[^'\s]+/);
  if (m) uri = m[0];
});
daemon.stderr.on("data", (d) => process.stderr.write(`  [daemon] ${d}`));

const srv = spawn(process.execPath, [`${here}serve.mjs`, String(PORT)], { stdio: "inherit" });
const cleanup = () => { try { daemon.kill(); } catch {} try { srv.kill(); } catch {} };
process.on("exit", cleanup);

let browser;
try {
  for (let i = 0; i < 100 && !uri; i++) await sleep(50);
  if (!uri) throw new Error(`daemon never printed a connect URI; stdout=${JSON.stringify(daemonOut)}`);
  console.log("daemon listening:", uri.replace(/\/[0-9a-f]{64}\?/, "/<token>?"));

  for (let i = 0; i < 50; i++) {
    try { await fetch(`http://localhost:${PORT}/web/`); break; } catch { await sleep(100); }
  }

  browser = await chromium.launch({ executablePath: chromiumPath() });
  const page = await browser.newPage();
  page.on("console", (m) => { if (m.type() === "error") console.log("  [page error]", m.text()); });
  page.on("pageerror", (e) => console.log("  [pageerror]", e.message));

  // The page asks before dialing a `?daemon=` link; pre-approve this daemon (as a user
  // who approved it earlier would have) so the run connects without the prompt.
  await page.addInitScript(([k, v]) => localStorage.setItem(k, JSON.stringify([v])), [APPROVALS_KEY, approvalEntry(daemonIdentity(uri))]);
  const pageUrl = `http://localhost:${PORT}/web/?daemon=${encodeURIComponent(uri)}`;
  await page.goto(pageUrl);

  const isolated = await page.evaluate(() => self.crossOriginIsolated);
  check("page is cross-origin isolated (SAB transport active)", isolated === true, `isolated=${isolated}`);

  await page.waitForFunction(() => window.__bemtvi !== undefined, null, { timeout: 15000 });
  await page.evaluate(() => window.__bemtvi.ready);
  check("Worker booted + dialed the daemon (window.__bemtvi.ready resolved)", true);

  // ── 1. head: the daemon repo's branch round-trips over the wire ──────────────────────────
  await luaResult(page, `_G.__b, _G.__berr = nil, nil
     btv.git.head("${trackedFile}"):next(
       function(h) _G.__b = h.branch end,
       function(e) _G.__berr = e.code end)
     return 1`);
  const branch = await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__b or _G.__berr)").then((r) => r.result),
    (v) => /main|E[A-Z]/.test(String(v)));
  check("btv.git.head returns the daemon repo's branch (over WebTransport)",
    /main/.test(String(branch)), `branch=${JSON.stringify(branch)}`);

  // ── 2. show: the HEAD blob from the daemon's object store, NOT the edited working tree ────
  await luaResult(page, `_G.__s, _G.__serr = nil, nil
     btv.git.show("${trackedFile}", "HEAD"):next(
       function(bytes) _G.__s = bytes end,
       function(e) _G.__serr = e.code end)
     return 1`);
  const blob = await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__s or _G.__serr)").then((r) => r.result),
    (v) => /a\\nb\\nc|EDITED|E[A-Z]/.test(String(v)));
  check("btv.git.show returns the HEAD blob from the daemon's object store (not the worktree)",
    /a\\nb\\nc/.test(String(blob)) && !/EDITED/.test(String(blob)), `blob=${JSON.stringify(blob)}`);

  // ── 3. discover outside a repo REJECTS with err.code == "ENOREPO" over the wire ───────────
  await luaResult(page, `_G.__code = nil
     btv.git.discover("${noRepo}"):next(
       function(_) _G.__code = "RESOLVED?!" end,
       function(e) _G.__code = e.code end)
     return 1`);
  const code = await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__code)").then((r) => r.result),
    (v) => !/^nil$/.test(String(v)));
  check("btv.git.discover outside a repo rejects with err.code == ENOREPO over the wire",
    /ENOREPO/.test(String(code)), `code=${JSON.stringify(code)}`);

  // ── 4. clone (a MUTATION verb) runs daemon-side, landing a real worktree over the wire ────
  await luaResult(page, `_G.__c, _G.__cerr = nil, nil
     btv.git.clone("${root}", "${cloneDir}"):next(
       function(dir) _G.__c = dir end,
       function(e) _G.__cerr = e.code end)
     return 1`);
  const cloned = await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__c or _G.__cerr)").then((r) => r.result),
    (v) => !/^nil$/.test(String(v)), 20000);
  const fileOnDisk = existsSync(join(cloneDir, "file.txt"));
  // The clone checked out HEAD (committed "a\nb\nc\n"), NOT the daemon repo's edited worktree.
  const content = fileOnDisk ? readFileSync(join(cloneDir, "file.txt"), "utf8") : "";
  check("btv.git.clone (mutation verb) resolves over the wire + lands the worktree on the daemon disk",
    fileOnDisk && content === "a\nb\nc\n" && String(cloned).includes(cloneDir),
    `cloned=${JSON.stringify(cloned)} fileOnDisk=${fileOnDisk} content=${JSON.stringify(content)}`);

  // ── 5. status { ignored = true }: the opt-in flag crosses the wire ────────────────────────
  // `opts.ignored` is a field on the status job; a codec that drops it silently degrades a
  // browser session to "no ignored paths" — a feature that works natively and not remotely.
  // The wholly-ignored `build/` must arrive COLLAPSED (one entry, not one per .o file), which
  // is what makes this affordable for a file tree.
  const statusCall = (opts) => `_G.__st, _G.__sterr = nil, nil
     btv.git.status("${root}"${opts}):next(
       function(r)
         local out = {}
         for _, e in ipairs(r.entries) do out[#out + 1] = e.path .. "=" .. e.index .. e.worktree end
         table.sort(out)
         _G.__st = table.concat(out, ",")
       end,
       function(e) _G.__sterr = e.code end)
     return 1`;
  const readStatus = () => until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__st or _G.__sterr)").then((r) => r.result),
    (v) => !/^nil$/.test(String(v)), 15000);

  await luaResult(page, statusCall(""));
  const plain = String(await readStatus());
  check("btv.git.status default does NOT report ignored paths over the wire",
    /file\.txt= M/.test(plain) && !/!!/.test(plain), `status=${JSON.stringify(plain)}`);

  await luaResult(page, statusCall(", { ignored = true }"));
  const withIgnored = String(await readStatus());
  check("btv.git.status { ignored = true } crosses the wire (build/ collapsed to one !! entry)",
    /noise\.log=!!/.test(withIgnored) &&
      /build=!!/.test(withIgnored) &&
      !/build\/a\.o/.test(withIgnored),
    `status=${JSON.stringify(withIgnored)}`);

  // ── 6. diff_file { text, rev }: the buffer's text crosses the wire and is what is diffed ──
  // The worktree file holds "EDITED-IN-WORKTREE"; the text says otherwise, so counts that
  // match the text prove the text (not the disk) reached the daemon intact — including a
  // non-ASCII line, which the browser leg sends as a JSON string.
  const diffCall = (text) => `_G.__d, _G.__derr = nil, nil
     btv.git.diff_file("${root}", "${trackedFile}", { rev = "HEAD", text = ${JSON.stringify(text)} }):next(
       function(r) _G.__d = r.added .. "/" .. r.changed .. "/" .. r.removed .. "/" .. tostring(r.ignored) end,
       function(e) _G.__derr = e.code end)
     return 1`;
  const readDiff = () => until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__d or _G.__derr)").then((r) => r.result),
    (v) => !/^nil$/.test(String(v)), 15000);
  await luaResult(page, diffCall("a\nB\nc\nd\n"));
  const d1 = String(await readDiff());
  check("btv.git.diff_file { text } diffs the sent text, not the worktree (over the wire)",
    /1\/1\/0\/false/.test(d1), `diff=${JSON.stringify(d1)}`);
  await luaResult(page, diffCall("a\nbé\nc\n"));
  const d2 = String(await readDiff());
  check("btv.git.diff_file { text } carries non-ASCII text intact",
    /0\/1\/0\/false/.test(d2), `diff=${JSON.stringify(d2)}`);

  // ── 7. status { untracked = "all", rev }: the new options cross the wire ────────────────
  await luaResult(page, statusCall(', { untracked = "all", rev = "HEAD~1" }'));
  const vsPrev = String(await readStatus());
  check("btv.git.status { untracked = \"all\", rev } crosses the wire",
    /\.gitignore=A /.test(vsPrev) && /file\.txt= M/.test(vsPrev),
    `status=${JSON.stringify(vsPrev)}`);

  // ── 8. status { mtime = true }: each untracked entry's time and type ride the reply ────
  // A fresh untracked file with a known mtime; a whole-second one too, which a re-encoding
  // leg may turn into an integer.
  writeFileSync(join(root, "dated.txt"), "d\n");
  utimesSync(join(root, "dated.txt"), 1500000000.25, 1500000000.25);
  writeFileSync(join(root, "whole.txt"), "w\n");
  utimesSync(join(root, "whole.txt"), 1600000000, 1600000000);
  await luaResult(page, `_G.__st, _G.__sterr = nil, nil
     btv.git.status("${root}", { mtime = true }):next(
       function(r)
         local out = {}
         for _, e in ipairs(r.entries) do
           out[#out + 1] = e.path .. "=" .. tostring(e.type) .. ":"
             .. (e.mtime and string.format("%.3f", e.mtime) or "nil")
         end
         table.sort(out)
         _G.__st = table.concat(out, ",")
       end,
       function(e) _G.__sterr = e.code end)
     return 1`);
  const dated = String(await readStatus());
  check("btv.git.status { mtime = true } carries untracked mtime + type over the wire",
    /dated\.txt=file:1500000000\.250/.test(dated) &&
      /whole\.txt=file:1600000000\.000/.test(dated) &&
      /file\.txt=nil:nil/.test(dated),
    `status=${JSON.stringify(dated)}`);

  // ── 9. blame + commit: the runs, the blamed text and the keyed commit metadata ─────────
  // HEAD's file.txt was written by "initial"; HEAD itself is "ignore", one parent.
  await luaResult(page, `_G.__bl = nil
     btv.async(function()
       local b = btv.await(btv.git.blame("${trackedFile}"))
       local c = btv.await(btv.git.commit("${root}", "HEAD"))
       local runs = {}
       for _, e in ipairs(b.entries) do
         runs[#runs + 1] = e.start .. "+" .. e.count .. ":" .. b.commits[e.sha].summary .. ":" .. e.file
       end
       _G.__bl = b.text:gsub("\\n", "/") .. "|" .. table.concat(runs, ",") .. "|" .. c.summary .. "|" .. #c.parents
     end)():catch(function(e) _G.__bl = "err:" .. tostring(e.code or e) end)
     return 1`);
  const blamed = await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__bl)").then((r) => r.result),
    (v) => /\|ignore\||err:/.test(String(v)));
  check("btv.git.blame + btv.git.commit cross the wire",
    String(blamed).includes("a/b/c/|1+3:initial:file.txt|ignore|1"), `blame=${JSON.stringify(blamed)}`);

  // ── 10. show { merge_base }: the flag crosses the wire ──────────────────────────────────
  await luaResult(page, `_G.__mb = nil
     btv.async(function()
       local mb = btv.await(btv.git.show("${trackedFile}", "side", { merge_base = true }))
       local tip = btv.await(btv.git.show("${trackedFile}", "side"))
       _G.__mb = mb:gsub("\\n", "/") .. "|" .. tip:gsub("\\n", "/")
     end)():catch(function(e) _G.__mb = "err:" .. tostring(e.code or e) end)
     return 1`);
  const mb = await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__mb)").then((r) => r.result),
    (v) => /\||err:/.test(String(v)));
  check("btv.git.show { merge_base } reads the fork point over the wire",
    String(mb).includes("a/b/c/|SIDE/"), `show=${JSON.stringify(mb)}`);

  // ── 11. diff_file's `binary` and blame's `previous_file` cross the wire ─────────────────
  // Without the 8th diff element a browser session reads a changed binary file as "no
  // change"; without the 6th blame element it cannot follow a rename to the parent.
  await luaResult(page, `_G.__bp = nil
     btv.async(function()
       local disk = btv.await(btv.git.diff_file("${repo2}", "${join(repo2, "bin.dat")}"))
       local sent = btv.await(btv.git.diff_file("${repo2}", "${join(repo2, "b.txt")}", { text = "x\\0y\\n" }))
       local plain = btv.await(btv.git.diff_file("${repo2}", "${join(repo2, "b.txt")}", { text = "x\\n" }))
       local b = btv.await(btv.git.blame("${join(repo2, "b.txt")}"))
       local runs = {}
       for _, e in ipairs(b.entries) do
         runs[#runs + 1] = e.start .. ":" .. b.commits[e.sha].summary .. ":" .. e.file .. "<" .. tostring(e.previous_file)
       end
       _G.__bp = tostring(disk.binary) .. "/" .. #disk.hunks .. "|" .. tostring(sent.binary) .. "|"
         .. tostring(plain.binary) .. "/" .. #plain.hunks .. "|" .. table.concat(runs, ",")
     end)():catch(function(e) _G.__bp = "err:" .. tostring(e.code or e) .. ":" .. tostring(e.message) end)
     return 1`);
  const bp = String(await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__bp)").then((r) => r.result),
    (v) => /\|.*\||err:/.test(String(v)), 15000));
  check("btv.git.diff_file's `binary` crosses the wire (disk and sent text; false for text)",
    bp.includes("true/0|true|false/1|"), `got=${JSON.stringify(bp)}`);
  check("btv.git.blame's `previous_file` crosses the wire (rename source; nil for the adder)",
    bp.includes("1:one:a.txt<nil") && bp.includes("2:two:b.txt<a.txt"), `got=${JSON.stringify(bp)}`);

  // ── 12. diff_file's `untracked`, and a path inside .git rejects ENOREPO over the wire ────
  await luaResult(page, `_G.__ut = nil
     btv.async(function()
       local n = btv.await(btv.git.diff_file("${repo2}", "${join(repo2, "new.txt")}"))
       local t = btv.await(btv.git.diff_file("${repo2}", "${join(repo2, "b.txt")}"))
       local cfg = "${join(repo2, ".git", "config")}"
       local ok, e = pcall(btv.await, btv.git.diff_file(cfg, cfg))
       _G.__ut = tostring(n.untracked) .. "|" .. tostring(t.untracked) .. "|" .. (ok and "ok" or tostring(e.code))
     end)():catch(function(e) _G.__ut = "err:" .. tostring(e.code or e) .. ":" .. tostring(e.message) end)
     return 1`);
  const ut = String(await until(page,
    () => window.__bemtvi.execLua("return tostring(_G.__ut)").then((r) => r.result),
    (v) => /\|.*\||err:/.test(String(v)), 15000));
  check("btv.git.diff_file's `untracked` crosses the wire, and a .git path rejects ENOREPO",
    ut.includes("true|false|ENOREPO"), `got=${JSON.stringify(ut)}`);

  await browser.close();
} catch (e) {
  console.error("verify-git-op error:", e);
  failures++;
} finally {
  try { if (browser) await browser.close(); } catch {}
  cleanup();
}

console.log(failures === 0
  ? "\nALL PASS — browser btv.git runs on a real bemtvi --daemon over WebTransport (head, show-from-object-store, ENOREPO reject, clone, status+ignored, blame, commit, binary, previous_file, untracked, .git paths)"
  : `\n${failures} FAILED`);
process.exit(failures === 0 ? 0 : 1);
