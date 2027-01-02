// site/scanner.js and site/scanner.wasm in Node: `node --test wasm/scanner_test.mjs`. Run build.sh first.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { Scanner } from "../site/scanner.js";
import { cornersOf, drawn, symbol, symbols } from "./symbols.mjs";

const WASM = new URL("../site/scanner.wasm", import.meta.url);

function assertNear(corners, expected, tolerance) {
  assert.equal(corners.length, 4);
  corners.forEach(({ x, y }, i) => {
    const far = Math.hypot(x - expected[i].x, y - expected[i].y);
    assert.ok(far <= tolerance, `corner ${i} is at ${x}, ${y} instead of ${expected[i].x}, ${expected[i].y}`);
  });
}

test("symbols of each version, level, mask and encoding", async () => {
  const scanner = await Scanner.load();
  for (const s of symbols) {
    const codes = scanner.scan(drawn(s, 4), { thorough: true });
    assert.equal(codes.length, 1, s.name);
    const [code] = codes;
    if (s.text !== null) assert.equal(code.text, s.text, s.name);
    if (s.bytes) assert.deepEqual(code.bytes, new Uint8Array(Buffer.from(s.bytes, "base64")), s.name);
    assert.deepEqual([code.version, code.level, code.mask, code.corrected], [s.version, s.level, s.mask, 0], s.name);
    assertNear(code.corners, cornersOf(s, 4), 4);
    const sequence = code.sequence && { index: code.sequence.index, count: code.sequence.count };
    assert.deepEqual(sequence, s.count ? { index: s.index, count: s.count } : undefined, s.name);
    assert.ok(!("mirrored" in code) && !("gs1" in code), s.name);
  }
});

test("a mirrored symbol", async () => {
  const scanner = await Scanner.load();
  const { data, width, height } = drawn(symbol("version 3-M"), 5);
  const mirrored = new Uint8ClampedArray(data.length);
  for (let i = 0; i < width * height; i++) {
    const x = i % width;
    mirrored.set(data.subarray(i * 4, i * 4 + 4), (i - x + width - 1 - x) * 4);
  }
  const [code] = scanner.scan({ data: mirrored, width, height }, { thorough: true });
  assert.equal(code.text, symbol("version 3-M").text);
  assert.equal(code.mirrored, true);
});

test("the same scanner takes pictures of any size, one after the other", async () => {
  const scanner = await Scanner.load();
  const s = symbol("version 7-Q");
  const pictures = [2, 9, 3, 20, 4, 20, 2].map((module) => ({ module, ...drawn(s, module) }));
  for (let round = 0; round < 3; round++) {
    for (const { module, ...picture } of pictures) {
      const [code] = scanner.scan(picture);
      assert.equal(code?.text, s.text, `${module} pixels for each module`);
      assertNear(code.corners, cornersOf(s, module), module);
    }
    assert.deepEqual(scanner.scan({ data: new Uint8Array(400 * 100 * 4), width: 400, height: 100 }), []);
  }
});

test("transparent pictures", async () => {
  const scanner = await Scanner.load();
  const s = symbol("version 2-H");
  const dark = drawn(s, 4, { light: [0, 0, 0, 0] });
  assert.equal(scanner.scan(dark)[0]?.text, s.text);
  // On white paper, the light modules that are left of this one can't be seen.
  const light = drawn(s, 4, { dark: [0, 0, 0, 0] });
  assert.deepEqual(scanner.scan(light), []);
  assert.equal(scanner.scan(light, { thorough: true })[0]?.text, s.text);
});

test("pictures without pixels have no codes", async () => {
  const scanner = await Scanner.load();
  assert.deepEqual(scanner.scan({ data: new Uint8ClampedArray(), width: 0, height: 0 }), []);
  assert.deepEqual(scanner.scan({ data: new Uint8ClampedArray(), width: 0, height: 5 }), []);
  for (const [width, height] of [[1, 1], [1, 300], [300, 1], [20, 21]]) {
    assert.deepEqual(scanner.scan({ data: new Uint8Array(width * height * 4), width, height }, { thorough: true }), []);
  }
});

test("a source that isn't a picture is refused, and the scanner goes on", async () => {
  const scanner = await Scanner.load();
  assert.throws(() => scanner.scan({ data: new Uint8Array(15), width: 2, height: 2 }), TypeError);
  assert.throws(() => scanner.scan({ data: new Float32Array(16), width: 2, height: 2 }), TypeError);
  assert.throws(() => scanner.scan({ data: new Uint8Array(16), width: -2, height: -2 }), TypeError);
  assert.throws(() => scanner.scan("picture.png"), TypeError);
  assert.equal(scanner.scan(drawn(symbol("mask 1"), 4))[0].text, "mask 1");
});

test("after a trap, the next scan works again", async (t) => {
  const module = await WebAssembly.compile(readFileSync(WASM));
  const instance = await WebAssembly.instantiate(module);
  t.mock.method(WebAssembly, "instantiate", async () => instance);
  const scanner = await Scanner.load(module);
  // Fewer pixels than the size needs. The scanner never passes that on, so it takes a call past it.
  assert.throws(() => instance.exports.qr_scan(instance.exports.qr_new(), 0, 0, 5, 5, 0), WebAssembly.RuntimeError);
  const picture = drawn(symbol("mask 2"), 4);
  assert.throws(() => scanner.scan(picture), WebAssembly.RuntimeError);
  for (let i = 0; i < 3; i++) assert.equal(scanner.scan(picture)[0].text, "mask 2");
});

test("loading from an address, bytes and a module", async () => {
  const bytes = readFileSync(WASM);
  const picture = drawn(symbol("mask 3"), 4);
  for (const from of [WASM, bytes, new Uint8Array(bytes).buffer, new WebAssembly.Module(bytes),
    `data:application/wasm;base64,${bytes.toString("base64")}`]) {
    assert.equal((await Scanner.load(from)).scan(picture)[0].text, "mask 3");
  }
  await assert.rejects(Scanner.load(new Uint8Array(8)), WebAssembly.CompileError);
});

test("a freed scanner says so", async () => {
  const scanner = await Scanner.load();
  scanner.free();
  assert.throws(() => scanner.scan(drawn(symbol("mask 0"), 4)), /freed/);
});
