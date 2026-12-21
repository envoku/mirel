// The sweep driver's own parts, with no browser and no network:
//   node --test tools/sweep/sweep.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import zlib from "node:zlib";

import { challenge, chromeIdleShares, idleSummary, memorySum, spinning, normalize, readPng, similarity, topCauses } from "./sweep.mjs";

// A PNG of `width` by `height`, RGB, each pixel `colour(x, y)`.
function png(width, height, colour) {
  const raw = Buffer.alloc((width * 3 + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (width * 3 + 1)] = 0;
    for (let x = 0; x < width; x++) {
      const [r, g, b] = colour(x, y);
      const o = y * (width * 3 + 1) + 1 + x * 3;
      raw[o] = r;
      raw[o + 1] = g;
      raw[o + 2] = b;
    }
  }
  const chunk = (name, data) => {
    const length = Buffer.alloc(4);
    length.writeUInt32BE(data.length);
    return Buffer.concat([length, Buffer.from(name, "latin1"), data, Buffer.alloc(4)]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", zlib.deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

test("a PNG is read back as it was written", () => {
  const image = readPng(png(3, 2, (x, y) => [x * 10, y * 20, 7]));
  assert.equal(image.width, 3);
  assert.equal(image.height, 2);
  assert.deepEqual([...image.pixels.subarray(4 * 4, 4 * 4 + 4)], [10, 20, 7, 255]);
});

test("a page is like itself, and a blank page unlike one of text", () => {
  const text = readPng(png(128, 80, (x, y) => ((x >> 2) % 3 === 0 && y % 8 < 4 ? [0, 0, 0] : [255, 255, 255])));
  const blank = readPng(png(128, 80, () => [255, 255, 255]));
  assert.equal(similarity(text, text), 1);
  assert.ok(similarity(text, blank) < 0.8, String(similarity(text, blank)));
});

test("a console line's URLs, numbers and ids are taken out", () => {
  assert.equal(
    normalize("Uncaught TypeError: x at https://a.example/b.js?v=3:12:5 id 0123abcdef9"),
    "Uncaught TypeError: x at <url> id <id>",
  );
});

test("the causes are ranked by the sites they hit", () => {
  const rows = [
    { id: "a", mirel: { counters: { missing: { MediaSource: 2 } }, console: [] } },
    { id: "b", mirel: { counters: { missing: { MediaSource: 1, foo: 9 }, stackOverflows: 1 }, console: [] } },
  ];
  const causes = topCauses(rows);
  assert.equal(causes[0].key, "missing: MediaSource");
  assert.equal(causes[0].sites, 2);
  assert.equal(causes[0].total, 3);
  assert.ok(causes.some((c) => c.key === "stack: Maximum call stack" && c.sites === 1));
});

test("what a page did left alone is its counts after the idle less those before", () => {
  const mirel = {
    idleSeconds: 10,
    counters: { frames: 1, layouts: 1, tasks: { timers: 2 }, frameCauses: { changed: 1 } },
    idleCounters: { frames: 49, layouts: 45, tasks: { timers: 69, events: 3 }, frameCauses: { changed: 21, animation: 27 } },
  };
  assert.equal(idleSummary(mirel), "frames 48, tasks 70, layouts 44 (changed 20, animation 27) in 10 s");
  assert.equal(idleSummary({ counters: {} }), "-");
});

test("Chrome's share of a core left alone is its processes' CPU time over the time", () => {
  const before = [
    { id: 1, type: "browser", cpuTime: 2 },
    { id: 2, type: "renderer", cpuTime: 5 },
    { id: 3, type: "GPU", cpuTime: 1 },
  ];
  const after = [
    { id: 1, type: "browser", cpuTime: 2.1 },
    { id: 2, type: "renderer", cpuTime: 5.5 },
    { id: 4, type: "renderer", cpuTime: 0.25 },
    { id: 3, type: "GPU", cpuTime: 1.2 },
  ];
  assert.deepEqual(chromeIdleShares(before, after, 10), { renderers: 0.075, browser: 0.01, gpu: 0.02 });
  assert.equal(chromeIdleShares(null, after, 10), null);
});

test("the processes' memory is the sum of their private bytes and working sets", () => {
  assert.deepEqual(memorySum("100 40\r\n 200 60 \n"), { private: 300, workingSet: 100, processes: 2 });
  assert.equal(memorySum(""), null);
  assert.equal(memorySum("not numbers"), null);
});

test("a renderer that turns more than a thousand times a second left alone is flagged", () => {
  assert.equal(spinning({ loopTurns: { most: 160000 } }), 160000);
  assert.equal(spinning({ loopTurns: { most: 12 } }), null);
  assert.equal(spinning({}), null);
});

test("a bot wall in place of a site is named, a login's badge is not", () => {
  assert.equal(challenge("Reddit - Prove your humanity", ""), "Prove your humanity");
  assert.equal(challenge("Just a moment...", ""), "Just a moment");
  assert.equal(challenge("", "Our systems have detected unusual traffic from your network"), "unusual traffic");
  assert.equal(challenge("au.pcpartpicker.com", "au.pcpartpicker.com\nPerforming security verification\nThis website uses a security service"), "Performing security verification");
  assert.equal(challenge("Sign in", "This site is protected by reCAPTCHA and the Google Privacy Policy"), null);
  assert.equal(challenge("r/rust", "Rust programming language"), null);
});
