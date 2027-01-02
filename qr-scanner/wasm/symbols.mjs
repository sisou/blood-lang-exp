// Symbols for the tests of the web side, from fixtures/symbols.json, which oracle/symbols.py makes with segno.

import { readFileSync } from "node:fs";

export const symbols = JSON.parse(readFileSync(new URL("../fixtures/symbols.json", import.meta.url), "utf8"));
export const symbol = (name) => symbols.find((s) => s.name === name);

/**
 * A symbol as RGBA pixels, with `module` pixels for each module and a margin of four modules. `light` and `dark` are
 * its colours.
 */
export function drawn({ size, grid }, module, { light = [255, 255, 255, 255], dark = [0, 0, 0, 255] } = {}) {
  const bits = Buffer.from(grid, "base64");
  const side = (size + 8) * module;
  const data = new Uint8ClampedArray(side * side * 4);
  for (let y = 0; y < side; y++) {
    for (let x = 0; x < side; x++) {
      const column = Math.floor(x / module) - 4;
      const row = Math.floor(y / module) - 4;
      const isInside = column >= 0 && row >= 0 && column < size && row < size;
      const i = row * size + column;
      const isDark = isInside && (bits[i >> 3] >> (7 - (i % 8))) & 1;
      data.set(isDark ? dark : light, (y * side + x) * 4);
    }
  }
  return { data, width: side, height: side };
}

/** The corners of a symbol that `drawn` has drawn. */
export function cornersOf({ size }, module) {
  const near = 4 * module;
  const far = (size + 4) * module;
  return [[near, near], [far, near], [far, far], [near, far]].map(([x, y]) => ({ x, y }));
}
