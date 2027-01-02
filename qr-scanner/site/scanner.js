/**
 * Finds and reads QR codes in canvases, videos, pictures and raw pixels. It works in browsers, workers and Node, and
 * needs only scanner.wasm, which belongs next to this file.
 *
 *     import { Scanner } from "./scanner.js";
 *     const scanner = await Scanner.load();
 *     for (const code of scanner.scan(canvas)) console.log(code.text);
 */

/**
 * @typedef {object} Code
 * @property {string} text
 * @property {Uint8Array} bytes The content as it is stored, before its characters are decoded.
 * @property {number} version From 1 for 21 × 21 modules to 40 for 177 × 177.
 * @property {"L" | "M" | "Q" | "H"} level How much damage the symbol can take, from little to much.
 * @property {number} mask From 0 to 7.
 * @property {number} corrected The number of wrong codewords that were corrected.
 * @property {{ x: number, y: number }[]} corners In pixels of the source: top left, top right, bottom right and bottom
 *   left, as seen in the symbol. In the picture it can be turned.
 * @property {true} [mirrored] The symbol was seen in a mirror.
 * @property {true} [gs1] The content is a list of GS1 elements, such as the number and the expiry date of a product.
 * @property {{ index: number, count: number, parity: number }} [sequence] The symbol is one of several that share a
 *   message. `index` starts at 0, and `parity` is the same in all of them.
 */

/** @typedef {{ data: Uint8ClampedArray | Uint8Array, width: number, height: number }} Pixels RGBA, four bytes each. */

/** Pictures with more pixels than this are scaled down. Safari on phones has no larger canvases. */
const MAX_PIXELS = 4096 * 4096;

export class Scanner {
  #module;
  /** The exports of the running instance. */
  #blood = null;
  #session;
  /** Memory of the instance for the pixels. It's kept from picture to picture and only grows. */
  #input;
  /** Where sources are drawn to get at their pixels. */
  #canvas = null;

  /** Use `Scanner.load()`. */
  constructor(module) {
    this.#module = module;
  }

  /**
   * @param {URL | string | BufferSource | WebAssembly.Module} [from] The address of scanner.wasm, its bytes, or the
   *   compiled module. By default the file next to this one.
   * @returns {Promise<Scanner>}
   */
  static async load(from = new URL("scanner.wasm", import.meta.url)) {
    const module = from instanceof WebAssembly.Module ? from : await WebAssembly.compile(await bytesOf(from));
    const scanner = new Scanner(module);
    scanner.#start(await WebAssembly.instantiate(module));
    return scanner;
  }

  #start(instance) {
    this.#blood = instance.exports;
    this.#blood.__wasm_call_ctors();
    this.#session = this.#blood.qr_new();
    this.#input = { at: 0, size: 0 };
  }

  /**
   * All codes in a picture. A source without pixels, such as a video that hasn't loaded yet, has none.
   *
   * The source can be a canvas of any kind, a video, an image, an ImageBitmap, a VideoFrame, ImageData or anything else
   * with `data`, `width` and `height`. Scan a WebGL canvas right after drawing to it, because browsers clear it once
   * it's on the screen. Sources with more than 16.8 million pixels are scaled down to that, but not raw pixels. An
   * image with `srcset` counts with its `naturalWidth`. To get all pixels of a "2x" one, scan
   * `await createImageBitmap(image)`.
   *
   * @param {Exclude<CanvasImageSource, SVGImageElement> | Pixels} source
   * @param {object} [options]
   * @param {boolean} [options.thorough] Takes more time to find more. That's good for a single picture. In a video, the
   *   next frame is another chance.
   * @returns {Code[]}
   */
  scan(source, { thorough = false } = {}) {
    if (!this.#module) throw new Error("This scanner was freed");
    const [width, height] = sizeOf(source);
    if (width === 0 || height === 0) return [];
    if (source.data) return this.#read(source.data, width, height, thorough);
    const scale = Math.min(1, Math.sqrt(MAX_PIXELS / (width * height)));
    const w = Math.max(1, Math.floor(width * scale));
    const h = Math.max(1, Math.floor(height * scale));
    const codes = this.#read(this.#draw(source, w, h), w, h, thorough);
    for (const corner of codes.flatMap((code) => code.corners)) {
      corner.x *= width / w;
      corner.y *= height / h;
    }
    return codes;
  }

  /** Lets go of the memory. The scanner can't be used afterwards. */
  free() {
    this.#module = this.#blood = this.#canvas = null;
  }

  /** The pixels of a source. Going through a canvas of our own works for every source and leaves the source alone. */
  #draw(source, width, height) {
    this.#canvas ??= globalThis.document ? document.createElement("canvas") : new OffscreenCanvas(width, height);
    if (this.#canvas.width !== width) this.#canvas.width = width;
    if (this.#canvas.height !== height) this.#canvas.height = height;
    const context = this.#canvas.getContext("2d", { willReadFrequently: true });
    // Replaces the picture before, also where the new one is transparent.
    context.globalCompositeOperation = "copy";
    context.imageSmoothingQuality = "high";
    context.drawImage(source, 0, 0, width, height);
    try {
      return context.getImageData(0, 0, width, height).data;
    } catch (error) {
      // Once it holds a picture from elsewhere, a canvas stays unreadable.
      this.#canvas = null;
      if (error.name !== "SecurityError") throw error;
      throw new DOMException(
        "The picture comes from another site, and the browser doesn't let this page read it. That site has to allow " +
          'it with CORS headers, and the image or video needs crossOrigin = "anonymous".', "SecurityError");
    }
  }

  #read(data, width, height, thorough) {
    if (!this.#blood) this.#start(new WebAssembly.Instance(this.#module));
    const blood = this.#blood;
    // A fresh view each time, because the memory can move when it grows.
    const view = (at, size) => new Uint8Array(blood.memory.buffer, at, size);
    try {
      const at = this.#roomFor(data.length);
      view(at, data.length).set(data);
      const length = blood.qr_scan(this.#session, at, data.length, width, height, thorough);
      const answer = blood.blood_alloc(length, 16) >>> 0;
      blood.qr_answer(this.#session, answer, length);
      const codes = JSON.parse(new TextDecoder().decode(view(answer, length)));
      blood.blood_free(answer, length);
      return codes.map((code) => ({
        ...code,
        bytes: Uint8Array.from(atob(code.bytes), (char) => char.charCodeAt(0)),
        corners: code.corners.map(([x, y]) => ({ x, y })),
      }));
    } catch (error) {
      // An instance that has failed once refuses everything. The next scan starts a new one.
      this.#blood = null;
      throw error;
    }
  }

  #roomFor(size) {
    if (size > this.#input.size) {
      if (this.#input.at) this.#blood.blood_free(this.#input.at, this.#input.size);
      this.#input = { at: this.#blood.blood_alloc(size, 16) >>> 0, size };
      if (!this.#input.at) throw new RangeError("There isn't enough memory for a picture of this size");
    }
    return this.#input.at;
  }
}

/** The bytes of scanner.wasm. Node can't fetch files, so it reads them. */
async function bytesOf(from) {
  if (from instanceof ArrayBuffer || ArrayBuffer.isView(from)) return from;
  if (String(from).startsWith("file:")) return process.getBuiltinModule("node:fs").readFileSync(new URL(from));
  const response = await fetch(from);
  if (!response.ok) throw new Error(`${response.url}: ${response.status} ${response.statusText}`);
  return response.arrayBuffer();
}

/** The width and height of a source in its own pixels. They are zero as long as there's nothing to see. */
function sizeOf(source) {
  const width = source.videoWidth ?? source.naturalWidth ?? source.displayWidth ?? source.width;
  const height = source.videoHeight ?? source.naturalHeight ?? source.displayHeight ?? source.height;
  if (!(width >= 0 && height >= 0)) {
    throw new TypeError("Only canvases, videos, images and { data, width, height } can be scanned");
  }
  // Also a video without a frame yet, and an image that is still loading.
  if (width === 0 || height === 0 || source.readyState < 2 || source.complete === false) return [0, 0];
  const { data } = source;
  if (data && (data.BYTES_PER_ELEMENT !== 1 || data.length !== width * height * 4 || width % 1 || height % 1)) {
    throw new TypeError("The data needs four bytes for each of width × height pixels");
  }
  return [width, height];
}
