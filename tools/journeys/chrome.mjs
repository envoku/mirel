// A journey (tools/journeys/*.json) driven through the reference browser
// over its DevTools protocol, as mirel-browser --journey drives it
// through Mirel's own window: the same steps, timed alike, its record
// written as chrome.json beside Mirel's. A throwaway profile; headless
// unless the journey is windowed, then a window off the screen.
//
// node tools/journeys/chrome.mjs <journey.json> <out dir> [chrome.exe]
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";

const [file, out, exeGiven] = process.argv.slice(2);
const journey = JSON.parse(fs.readFileSync(file, "utf8"));
const exe = exeGiven || process.env.CHROME || "C:/Program Files/Google/Chrome/Application/chrome.exe";
fs.mkdirSync(out, { recursive: true });

const profile = fs.mkdtempSync(path.join(os.tmpdir(), "journey-"));
const flags = [
  "--remote-debugging-port=0",
  `--user-data-dir=${profile}`,
  "--no-first-run",
  "--no-default-browser-check",
  "--window-size=1280,800",
];
// The hosts Mirel's runs block (MIREL_NET_BLOCK, a comma list of
// domains): each, and its subdomains, fails to resolve here too.
const blocked = (process.env.MIREL_NET_BLOCK || "").split(",")
  .map((h) => h.trim().replace(/^\*\./, "").replace(/\.$/, "").toLowerCase()).filter(Boolean);
if (blocked.length) {
  const rules = blocked.flatMap((h) => [`MAP ${h} ~NOTFOUND`, `MAP *.${h} ~NOTFOUND`]);
  flags.push(`--host-resolver-rules=${rules.join(", ")}`);
}
if (journey.windowed) flags.push("--window-position=-3000,0");
else flags.push("--headless=new");
const chrome = spawn(exe, [...flags, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
const wsUrl = await new Promise((resolve, reject) => {
  let text = "";
  chrome.stderr.on("data", (d) => {
    text += d;
    const m = text.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) resolve(m[1]);
  });
  setTimeout(() => reject(new Error("no DevTools endpoint")), 30000);
});
const ws = new WebSocket(wsUrl);
await new Promise((r) => ws.addEventListener("open", r));
let next = 0;
const waiting = new Map();
const errors = [];
// Each tab's requests so far, by its session.
const requests = new Map();
ws.addEventListener("message", (e) => {
  const m = JSON.parse(e.data);
  if (m.id && waiting.has(m.id)) {
    waiting.get(m.id)(m);
    waiting.delete(m.id);
  } else if (m.method === "Network.requestWillBeSent" && m.sessionId) {
    requests.set(m.sessionId, (requests.get(m.sessionId) ?? 0) + 1);
  } else if (m.method === "Runtime.exceptionThrown") {
    const d = m.params.exceptionDetails;
    errors.push((d.exception && d.exception.description || d.text || "").split("\n")[0]);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    errors.push(m.params.args.map((a) => a.value ?? a.description ?? "").join(" "));
  }
});
const send = (method, params = {}, sessionId) => new Promise((resolve) => {
  const id = ++next;
  waiting.set(id, resolve);
  ws.send(JSON.stringify({ id, method, params, sessionId }));
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A PNG's pixels (8 bits a channel, RGB or RGBA, not interlaced) as
// 0xRRGGBB numbers, a row at a time.
function decodePng(png) {
  let at = 8;
  let width = 0, height = 0, channels = 4;
  const idat = [];
  while (at < png.length) {
    const length = png.readUInt32BE(at);
    const type = png.toString("ascii", at + 4, at + 8);
    const data = png.subarray(at + 8, at + 8 + length);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      channels = data[9] === 2 ? 3 : 4;
    } else if (type === "IDAT") idat.push(data);
    at += 12 + length;
  }
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const out = new Uint8Array(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const row = y * (stride + 1) + 1;
    for (let x = 0; x < stride; x++) {
      const v = raw[row + x];
      const a = x >= channels ? out[y * stride + x - channels] : 0;
      const b = y > 0 ? out[(y - 1) * stride + x] : 0;
      const c = x >= channels && y > 0 ? out[(y - 1) * stride + x - channels] : 0;
      let p;
      if (filter === 0) p = 0;
      else if (filter === 1) p = a;
      else if (filter === 2) p = b;
      else if (filter === 3) p = (a + b) >> 1;
      else {
        const e = a + b - c, pa = Math.abs(e - a), pb = Math.abs(e - b), pc = Math.abs(e - c);
        p = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      out[y * stride + x] = (v + p) & 0xff;
    }
  }
  const pixels = new Uint32Array(width * height);
  for (let i = 0; i < width * height; i++) {
    pixels[i] = (out[i * channels] << 16) | (out[i * channels + 1] << 8) | out[i * channels + 2];
  }
  return { width, height, pixels };
}

// What part of the kept page's pixels outside its masks differ now.
function differing(kept, now) {
  const then = kept.page;
  if (then.width !== now.width || then.height !== now.height) return 1;
  let seen = 0, differ = 0;
  for (let y = 0; y < then.height; y++) {
    for (let x = 0; x < then.width; x++) {
      if (kept.masks.some(([mx, my, w, h]) => x >= mx && x < mx + w && y >= my && y < my + h)) continue;
      const a = then.pixels[y * then.width + x], b = now.pixels[y * then.width + x];
      seen++;
      if ([16, 8, 0].some((s) => Math.abs(((a >> s) & 0xff) - ((b >> s) & 0xff)) > 24)) differ++;
    }
  }
  return seen ? differ / seen : 0;
}

const kept = new Map();
async function capture() {
  const r = await send("Page.captureScreenshot", { format: "png" }, session());
  return Buffer.from(r.result.data, "base64");
}

// The tabs, each a target and its session; the one shown.
const tabs = [];
async function openTab(url) {
  const { result: { targetId } } = await send("Target.createTarget", { url: "about:blank" });
  const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
  for (const m of ["Page.enable", "Runtime.enable", "Network.enable"]) await send(m, {}, sessionId);
  await send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false }, sessionId);
  tabs.push({ targetId, sessionId });
  if (url) await send("Page.navigate", { url }, sessionId);
  return tabs.length - 1;
}
let shown = await openTab(null);
const session = () => tabs[shown].sessionId;

// An expression's value, after the journey's prelude, or why not.
async function ask(expression) {
  const wrapped = `JSON.stringify((() => { ${journey.prelude || ""}; return (${expression}); })())`;
  const r = await send("Runtime.evaluate", { expression: wrapped, returnByValue: true, awaitPromise: false }, session());
  if (r.result?.exceptionDetails) return { error: r.result.exceptionDetails.text || "exception" };
  const value = r.result?.result?.value;
  return { value: value === undefined ? null : JSON.parse(value) };
}

const began = Date.now();
const done = [];
for (const [at, step] of journey.steps.entries()) {
  const name = step.name || `step${at}`;
  const start = Date.now();
  let ok = true;
  let value = null;
  try {
    if (step.open !== undefined) {
      await send("Page.navigate", { url: step.open }, session());
    } else if (step.newTab !== undefined) {
      shown = await openTab(step.newTab);
      await send("Target.activateTarget", { targetId: tabs[shown].targetId });
    } else if (step.switch !== undefined) {
      shown = step.switch;
      await send("Target.activateTarget", { targetId: tabs[shown].targetId });
      await send("Page.bringToFront", {}, session());
    } else if (step.wait !== undefined) {
      const timeout = step.timeout ?? 15000;
      ok = false;
      while (Date.now() - start < timeout) {
        const r = await ask(`!!(${step.wait})`);
        if (r.value === true) { ok = true; value = true; break; }
        value = r.error ?? r.value;
        await sleep(100);
      }
      if (!ok) value = "timed out";
    } else if (step.check !== undefined) {
      const r = await ask(`!!(${step.check})`);
      ok = r.value === true;
      value = r.error ?? r.value;
    } else if (step.click !== undefined) {
      const r = await ask(`(() => { const e = document.querySelector(${JSON.stringify(step.click)}); if (!e) return null; e.scrollIntoView({block: 'center'}); const b = e.getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]; })()`);
      if (Array.isArray(r.value)) {
        const [x, y] = r.value;
        for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
          await send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 }, session());
        }
        value = r.value;
      } else {
        ok = false;
        value = r.error ?? "no such element";
      }
    } else if (step.type !== undefined) {
      await send("Input.insertText", { text: step.type }, session());
    } else if (step.key !== undefined) {
      const key = step.key;
      const codes = { Enter: 13, Tab: 9, Escape: 27, ArrowDown: 40, ArrowUp: 38, Backspace: 8 };
      for (const type of ["keyDown", "keyUp"]) {
        await send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode: codes[key] ?? 0, text: key === "Enter" && type === "keyDown" ? "\r" : undefined }, session());
      }
    } else if (step.scroll !== undefined) {
      await send("Input.dispatchMouseEvent", { type: "mouseWheel", x: 640, y: 400, deltaX: 0, deltaY: step.scroll }, session());
    } else if (step.sleep !== undefined) {
      await sleep(step.sleep);
    } else if (step.sample !== undefined) {
      const every = step.every ?? 500;
      const span = step.for ?? 10000;
      const samples = [];
      while (Date.now() - start < span) {
        const r = await ask(step.sample);
        samples.push({ ms: Date.now() - start, value: r.error ?? r.value });
        await sleep(every);
      }
      value = samples;
    } else if (step.requests !== undefined) {
      value = requests.get(session()) ?? 0;
    } else if (step.painted !== undefined) {
      const r = await send("Runtime.evaluate", { expression: "new Promise(r => requestAnimationFrame(() => r(true)))", awaitPromise: true, returnByValue: true, timeout: step.timeout ?? 10000 }, session());
      ok = r.result?.result?.value === true;
      if (!ok) value = "no frame";
    } else if (step.keep !== undefined) {
      const mask = step.mask ?? "video";
      const r = await ask(`[...document.querySelectorAll(${JSON.stringify(mask)})].map(e => { const b = e.getBoundingClientRect(); return [b.x, b.y, b.width, b.height]; })`);
      const png = await capture();
      fs.writeFileSync(path.join(out, `chrome-${name}.png`), png);
      kept.set(name, { page: decodePng(png), masks: Array.isArray(r.value) ? r.value : [] });
      value = Array.isArray(r.value) ? r.value.length : (r.error ?? null);
      ok = Array.isArray(r.value);
    } else if (step.frames !== undefined) {
      const taken = [];
      for (const wanted of step.frames) {
        const left = wanted - (Date.now() - start);
        if (left > 0) await sleep(left);
        const ms = Date.now() - start;
        taken.push({ ms, png: await capture() });
      }
      const against = kept.get(step.against);
      if (!against) {
        ok = false;
        value = "nothing kept";
      } else {
        const tolerance = step.tolerance ?? 0.02;
        value = taken.map(({ ms, png }, n) => {
          fs.writeFileSync(path.join(out, `chrome-${name}-${n}.png`), png);
          const differ = differing(against, decodePng(png));
          if (differ > tolerance) ok = false;
          return { ms, differ: Math.round(differ * 10000) / 10000 };
        });
      }
    } else if (step.shot !== undefined) {
      const r = await send("Page.captureScreenshot", { format: "png" }, session());
      fs.writeFileSync(path.join(out, `chrome-${name}.png`), Buffer.from(r.result.data, "base64"));
    }
  } catch (error) {
    ok = false;
    value = String(error.message || error);
  }
  done.push({ name, ok, ms: Math.round((Date.now() - start) * 10) / 10, value });
}
const record = {
  id: journey.id,
  browser: "chrome",
  ok: done.every((d) => d.ok),
  ms: Date.now() - began,
  steps: done,
  errors,
};
fs.writeFileSync(path.join(out, "chrome.json"), JSON.stringify(record));
chrome.kill();
await sleep(1000);
try { fs.rmSync(profile, { recursive: true, force: true }); } catch {}
process.exit(0);
