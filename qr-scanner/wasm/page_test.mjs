// The page and site/scanner.js in a browser: `node --test wasm/page_test.mjs`. Run build.sh first. Needs Playwright
// with Chromium, installed globally.

import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import { after, before, test } from "node:test";
import { cornersOf, drawn, symbol } from "./symbols.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");

// ── Pictures and videos ────────────────────────────────────────────────────────────────────────

const HELLO = symbol("mask 4");
const OTHER = symbol("mask 5");
const WORDS = symbol("alphanumeric HTTPS://BLOOD-LANG.ORG/ $%*+ in version 9");
// Made with segno.
const LINK = {
  size: 25, text: "https://example.com/a?b=1&c=<b>",
  grid: "/mI/wSdQbpCLt16V26vK7BMRB/qq/gAHAMdUDCBf76bR5WWTVpGnmwzijIqoJPdYIO2u7PoAX0Q/pCowWXErpn+10dcO6ZQbBYOx/sKkgA==",
};
const SCRIPT = {
  size: 25, text: "javascript:alert(1)",
  grid: "/tI/wSiQbpbLt0SF26pC7BbJB/qq/gAnAH8JmPzAaIfGWfqyBDi1m+3HRqIfrkdZHxCCSfoAaMY/sarwXhErrZ/t1Etu6vpLBUNR/kxjgA==",
};
const MARKUP = {
  size: 25, text: "<img src=x onerror=alert(1)>",
  grid: "/rw/wTVQbosLt0H126XK7BHVB/qq/gFqANpzII6trias1iKvf9k0llfM3OPYnKc51FWbdf4AZEU/lyvwTbGbrb+V1MMe6HtvBaAf/tCYgA==",
};

/** A file for Playwright with a gray picture, as BMP, because that needs no compression. */
function bmp({ data, width, height }, name = "code.bmp") {
  const head = Buffer.alloc(54);
  head.write("BM");
  head.writeUInt32LE(54 + data.length, 2);
  head.writeUInt32LE(54, 10);
  head.writeUInt32LE(40, 14);
  head.writeInt32LE(width, 18);
  head.writeInt32LE(-height, 22);
  head.writeUInt16LE(1, 26);
  head.writeUInt16LE(32, 28);
  return { name, mimeType: "image/bmp", buffer: Buffer.concat([head, Buffer.from(data.buffer)]) };
}

/** A video for the fake camera: the picture on gray, wandering a little. Its sides must be even. */
function y4m({ data, width, height }, w = 640, h = 480) {
  const parts = [`YUV4MPEG2 W${w} H${h} F10:1 Ip A1:1 C420jpeg\n`];
  for (let frame = 0; frame < 10; frame++) {
    const planes = Buffer.alloc((w * h * 3) / 2, 128);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) planes[(y + 90) * w + x + 150 + frame * 4] = data[(y * width + x) * 4];
    }
    parts.push("FRAME\n", planes);
  }
  return Buffer.concat(parts.map((part) => Buffer.from(part)));
}

/** Records a second of the picture, wandering over a canvas. Runs on the page and returns WebM in Base64. */
async function record({ data, width, height }) {
  const canvas = document.createElement("canvas");
  canvas.width = 640;
  canvas.height = 480;
  const context = canvas.getContext("2d");
  const picture = await createImageBitmap(new ImageData(new Uint8ClampedArray(data), width, height));
  const recorder = new MediaRecorder(canvas.captureStream(), { mimeType: "video/webm", videoBitsPerSecond: 4e6 });
  const parts = [];
  recorder.ondataavailable = ({ data }) => parts.push(data);
  recorder.start();
  for (let i = 0; i < 25; i++) {
    context.fillStyle = "#789";
    context.fillRect(0, 0, 640, 480);
    context.drawImage(picture, 100 + i * 5, 100 + i * 2);
    await new Promise((resolve) => setTimeout(resolve, 40));
  }
  recorder.stop();
  await new Promise((resolve) => (recorder.onstop = resolve));
  const bytes = new Uint8Array(await new Blob(parts).arrayBuffer());
  return btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(""));
}

/** Pixels that `page.evaluate` can pass on. */
const plain = ({ data, width, height }) => ({ data: [...data], width, height });

// ── Browsers ───────────────────────────────────────────────────────────────────────────────────

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm" };
let server;
let scratch;

/** Cameras that don't exist, and nobody who has to allow them. */
const FAKE_CAMERA = ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"];

before(async () => {
  server = createServer(async ({ url }, response) => {
    const { pathname } = new URL(url, "http://localhost");
    if (pathname === "/empty") return response.setHeader("content-type", "text/html").end("<!doctype html>");
    if (pathname === "/code.bmp") return response.end(bmp(drawn(HELLO, 5)).buffer);
    try {
      const path = pathname === "/" ? "/index.html" : pathname;
      const body = await readFile(new URL(`../site${path}`, import.meta.url));
      response.setHeader("content-type", TYPES[extname(path)]).end(body);
    } catch {
      response.writeHead(404).end();
    }
  }).listen(0);
  await once(server, "listening");
  scratch = await mkdtemp(join(tmpdir(), "qr-scanner-"));
});
after(async () => {
  server.close();
  await rm(scratch, { recursive: true });
});

/** Opens a page in a browser of its own. At the end of the test, it must not have called other hosts or complained. */
async function open(t, path = "", { args = [], host = "localhost", init, ...options } = {}) {
  const browser = await chromium.launch({ args });
  const origin = `http://${host}:${server.address().port}`;
  const context = await browser.newContext({ ...options, baseURL: origin });
  const page = await context.newPage();
  page.setDefaultTimeout(15000);
  const trouble = [];
  page.on("console", (message) => message.type() === "error" && trouble.push(message.text()));
  page.on("pageerror", (error) => trouble.push(String(error)));
  page.on("request", (request) => {
    const url = request.url();
    if (!url.startsWith(`${origin}/`) && !/^(blob|data):/.test(url)) trouble.push(`request to ${url}`);
  });
  t.after(async () => {
    await browser.close();
    assert.deepEqual(trouble, []);
  });
  if (init) await page.addInitScript(init);
  await page.goto(`/${path}`);
  if (path === "") await page.locator("#choose:enabled").waitFor();
  return page;
}

/** Opens the page with a fake camera that shows a symbol. */
async function openWithCamera(t, options = {}) {
  const file = join(scratch, "camera.y4m");
  await writeFile(file, y4m(drawn(HELLO, 6)));
  return open(t, "", {
    args: [...FAKE_CAMERA, `--use-file-for-fake-video-capture=${file}`],
    permissions: ["camera"],
    ...options,
  });
}

const texts = (page) => page.locator("#codes .text").allTextContents();
const says = (page, text) => page.locator("#status").filter({ hasText: text }).waitFor();
const choose = (page, file) => page.locator("#file").setInputFiles(file);

// ── scanner.js ─────────────────────────────────────────────────────────────────────────────────

test("a canvas that the frames of a playing video are drawn to", async (t) => {
  const page = await open(t, "empty");
  const video = await page.evaluate(record, plain(drawn(HELLO, 6)));
  const results = await page.evaluate(async (video) => {
    const { Scanner } = await import(new URL("scanner.js", location.href));
    const scanner = await Scanner.load();
    const player = document.createElement("video");
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d");
    const results = { before: scanner.scan(player), frames: [] };
    player.muted = true;
    player.src = URL.createObjectURL(await (await fetch(`data:video/webm;base64,${video}`)).blob());
    await new Promise((resolve) => {
      player.onended = resolve;
      player.requestVideoFrameCallback(function step() {
        canvas.width = player.videoWidth;
        canvas.height = player.videoHeight;
        context.drawImage(player, 0, 0);
        results.frames.push(scanner.scan(canvas).map(({ text, corners }) => ({ text, x: corners[0].x })));
        player.requestVideoFrameCallback(step);
      });
      player.play();
    });
    results.video = scanner.scan(player).map(({ text }) => text);
    return results;
  }, video);
  assert.deepEqual(results.before, []);
  const read = results.frames.filter((codes) => codes.length === 1 && codes[0].text === HELLO.text);
  assert.ok(results.frames.length > 5, `${results.frames.length} frames`);
  assert.ok(read.length >= results.frames.length * 0.8, `${read.length} of ${results.frames.length} frames`);
  assert.ok(read.at(-1)[0].x > read[0][0].x + 30, "the corners follow the code");
  assert.deepEqual(results.video, [HELLO.text]);
});

/** Scans the picture, with five pixels for each module, in many kinds of sources. Runs on the page or in a worker. */
async function scanSources({ picture, module }) {
  const { Scanner } = await import(module);
  const scanner = await Scanner.load();
  const { width, height } = picture;
  const pixels = new ImageData(new Uint8ClampedArray(picture.data), width, height);
  const bitmap = await createImageBitmap(pixels);
  const results = {};
  const scan = (name, source) => (results[name] = scanner.scan(source));
  scan("ImageData", pixels);
  scan("ImageBitmap", bitmap);
  const canvas = new OffscreenCanvas(width, height);
  canvas.getContext("2d").drawImage(bitmap, 0, 0);
  scan("OffscreenCanvas", canvas);
  const frame = new VideoFrame(canvas, { timestamp: 0 });
  scan("VideoFrame", frame);
  frame.close();
  scan("closed VideoFrame", frame);
  const painted = new OffscreenCanvas(width, height);
  const gl = painted.getContext("webgl");
  gl.enable(gl.SCISSOR_TEST);
  for (let y = 0; y < height; y += 5) {
    for (let x = 0; x < width; x += 5) {
      const shade = picture.data[(y * width + x) * 4] / 255;
      gl.scissor(x, height - y - 5, 5, 5);
      gl.clearColor(shade, shade, shade, 1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
  }
  scan("WebGL canvas", painted);
  return results;
}

function checkSources(results) {
  const { "closed VideoFrame": closed, ...rest } = results;
  assert.deepEqual(closed, []);
  for (const [name, codes] of Object.entries(rest)) {
    assert.equal(codes.length, 1, name);
    assert.equal(codes[0].text, HELLO.text, name);
    codes[0].corners.forEach(({ x, y }, i) => {
      const expected = cornersOf(HELLO, 5)[i];
      assert.ok(Math.hypot(x - expected.x, y - expected.y) < 3, `${name}, corner ${i}`);
    });
  }
}

test("all kinds of sources", async (t) => {
  const page = await open(t, "empty");
  const module = new URL("scanner.js", page.url()).href;
  checkSources(await page.evaluate(scanSources, { picture: plain(drawn(HELLO, 5)), module }));
  const results = await page.evaluate(async ({ module, text }) => {
    const { Scanner } = await import(module);
    const scanner = await Scanner.load();
    const image = new Image();
    image.src = "code.bmp";
    const loading = scanner.scan(image).length;
    await image.decode();
    image.width = 20;
    // A canvas that nothing was drawn to yet can still get any kind of context after a scan.
    const canvas = document.createElement("canvas");
    return { loading, image: scanner.scan(image)[0].text === text, canvas: scanner.scan(canvas).length,
      zero: scanner.scan(Object.assign(canvas, { width: 0 })).length, webgl: !!canvas.getContext("webgl") };
  }, { module, text: HELLO.text });
  assert.deepEqual(results, { loading: 0, image: true, canvas: 0, zero: 0, webgl: true });
});

test("all kinds of sources in a worker", async (t) => {
  const page = await open(t, "empty");
  const module = new URL("scanner.js", page.url()).href;
  const results = await page.evaluate(({ picture, module, source }) => {
    const code = `onmessage = async ({ data }) => postMessage(await (${source})(data))`;
    const worker = new Worker(URL.createObjectURL(new Blob([code], { type: "text/javascript" })), { type: "module" });
    worker.postMessage({ picture, module });
    return new Promise((resolve, reject) => {
      worker.onmessage = ({ data }) => resolve(data);
      worker.onerror = ({ message }) => reject(new Error(message));
    });
  }, { picture: plain(drawn(HELLO, 5)), module, source: scanSources.toString() });
  checkSources(results);
});

test("a picture from another site gives a clear error, and the scanner goes on", async (t) => {
  const page = await open(t, "empty");
  // The same server under another name counts as another site. Here it's the test itself that calls it.
  const other = `http://127.0.0.1:${server.address().port}`;
  page.removeAllListeners("request");
  const results = await page.evaluate(async (other) => {
    const { Scanner } = await import(new URL("scanner.js", location.href));
    const scanner = await Scanner.load();
    const canvas = document.createElement("canvas");
    const image = new Image();
    image.src = `${other}/code.bmp`;
    await image.decode();
    canvas.width = canvas.height = 300;
    canvas.getContext("2d").drawImage(image, 0, 0);
    const results = [];
    for (const source of [image, canvas]) {
      try {
        scanner.scan(source);
      } catch ({ name, message }) {
        results.push({ name, message });
      }
    }
    const own = new Image();
    own.src = "code.bmp";
    await own.decode();
    return [...results, scanner.scan(own).length];
  }, other);
  assert.equal(results.length, 3);
  for (const { name, message } of results.slice(0, 2)) {
    assert.equal(name, "SecurityError");
    assert.match(message, /another site/);
  }
  assert.equal(results[2], 1);
});

// ── The page ───────────────────────────────────────────────────────────────────────────────────

for (const [name, init] of [
  ["the camera", undefined],
  ["the camera in a browser without requestVideoFrameCallback", () => {
    delete HTMLVideoElement.prototype.requestVideoFrameCallback;
  }],
]) {
  test(name, async (t) => {
    const page = await openWithCamera(t, { init });
    const before = await page.locator("#sources").boundingBox();
    await page.getByRole("button", { name: "Use camera" }).click();
    await page.locator("#codes li").waitFor();
    assert.deepEqual(await texts(page), [HELLO.text]);
    assert.match(await page.locator("#outlines path").last().getAttribute("d"), /^M[\d.]+ [\d.]+L.*Z$/);
    assert.deepEqual(await page.locator("#sources").boundingBox(), before);
    await page.waitForTimeout(500);
    assert.equal((await texts(page)).length, 1, "each code comes once");
    await page.getByRole("button", { name: "Stop camera" }).click();
    await says(page, "Point a camera");
    assert.equal(await page.evaluate(() => document.getElementById("video").srcObject), null);
  });
}

test("switching between cameras", async (t) => {
  const page = await open(t, "", {
    args: ["--use-fake-device-for-media-stream=device-count=2", FAKE_CAMERA[1]], permissions: ["camera"],
    init: () => {
      window.asked = [];
      const get = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
      navigator.mediaDevices.getUserMedia = async (wanted) => {
        const stream = await get(wanted);
        window.asked.push({ wanted: wanted.video, got: stream.getVideoTracks()[0] });
        return stream;
      };
    },
  });
  await page.getByRole("button", { name: "Use camera" }).click();
  const other = page.getByRole("button", { name: "Switch camera" });
  for (let i = 0; i < 2; i++) {
    await other.press("Enter");
    await page.waitForFunction((n) => window.asked.length === n, i + 2);
    await other.waitFor();
    assert.ok(await other.evaluate((button) => button === document.activeElement), "the button keeps the focus");
  }
  const asked = await page.evaluate(() => window.asked.map(({ wanted, got }) => (
    { facing: wanted.facingMode, id: got.getSettings().deviceId, state: got.readyState })));
  assert.equal(asked[0].facing, "environment");
  assert.notEqual(asked[0].id, asked[1].id);
  assert.equal(asked[0].id, asked[2].id);
  assert.deepEqual(asked.map(({ state }) => state), ["ended", "ended", "live"]);
});

test("the camera goes off when the page is hidden", async (t) => {
  const page = await openWithCamera(t);
  await page.getByRole("button", { name: "Use camera" }).click();
  await page.locator("#codes li").waitFor();
  await page.evaluate(() => {
    window.track = document.getElementById("video").srcObject.getTracks()[0];
    Object.defineProperty(document, "hidden", { value: true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await says(page, "turned off");
  assert.equal(await page.evaluate(() => window.track.readyState), "ended");
});

test("without permission, a camera or a secure page", async (t) => {
  for (const [options, text] of [
    [{ args: [FAKE_CAMERA[0], `${FAKE_CAMERA[1]}=deny`] }, "isn't allowed"],
    [{ args: [FAKE_CAMERA[1]] }, "No camera"],
    [{ host: "insecure.test", args: ["--host-resolver-rules=MAP insecure.test 127.0.0.1"] }, "https"],
  ]) {
    const page = await open(t, "", options);
    await page.getByRole("button", { name: "Use camera" }).click();
    await says(page, text);
    assert.equal(await page.getByRole("button", { name: "Use camera" }).count(), 1);
  }
});

test("a picture from a file", async (t) => {
  const page = await open(t);
  const before = await page.locator("#sources").boundingBox();
  const picker = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "Choose file" }).click();
  await (await picker).setFiles(bmp(drawn(HELLO, 5)));
  await says(page, "1 code found.");
  assert.deepEqual(await texts(page), [HELLO.text]);
  assert.deepEqual(await page.locator("#sources").boundingBox(), before);
  const [corner] = cornersOf(HELLO, 5);
  const [x, y] = (await page.locator("#outlines path").last().getAttribute("d")).match(/[\d.]+/g).map(Number);
  assert.ok(Math.hypot(x - corner.x, y - corner.y) < 3, `${x}, ${y}`);
  const blank = { data: new Uint8ClampedArray(300 * 200 * 4).fill(200), width: 300, height: 200 };
  await choose(page, bmp(blank));
  await says(page, "No code found");
  assert.equal(await page.locator("#outlines path").last().getAttribute("d"), "");
  await choose(page, bmp(drawn(OTHER, 5)));
  await says(page, "1 code found.");
  assert.deepEqual(await texts(page), [OTHER.text, HELLO.text]);
  // A known code comes to the top again.
  await choose(page, bmp(drawn(HELLO, 5)));
  await says(page, "1 code found.");
  assert.deepEqual(await texts(page), [HELLO.text, OTHER.text]);
  await page.getByRole("button", { name: "Clear" }).click();
  assert.deepEqual(await texts(page), []);
});

test("pictures that are dropped and pasted", async (t) => {
  const page = await open(t);
  const send = (type, file) => page.evaluate(({ type, name, mimeType, bytes }) => {
    const transfer = new DataTransfer();
    if (bytes) transfer.items.add(new File([new Uint8Array(bytes)], name, { type: mimeType }));
    const options = { bubbles: true, cancelable: true, dataTransfer: transfer, clipboardData: transfer };
    document.body.dispatchEvent(type === "paste" ? new ClipboardEvent(type, options) : new DragEvent(type, options));
  }, { type, name: file?.name, mimeType: file?.mimeType, bytes: file && [...file.buffer] });
  const isOver = () => page.locator("#stage.over").count();
  await send("dragover", bmp(drawn(HELLO, 3)));
  assert.equal(await isOver(), 1);
  await send("drop", bmp(drawn(HELLO, 3)));
  await says(page, "1 code found.");
  assert.equal(await isOver(), 0);
  await send("paste", bmp(drawn(OTHER, 3)));
  await page.locator("#codes li").nth(1).waitFor();
  assert.deepEqual(await texts(page), [OTHER.text, HELLO.text]);
  // Text on the clipboard isn't for the scanner.
  await send("paste");
  await says(page, "1 code found.");
});

test("a video from a file", async (t) => {
  const page = await open(t);
  const buffer = Buffer.from(await page.evaluate(record, plain(drawn(HELLO, 6))), "base64");
  await choose(page, { name: "code.webm", mimeType: "video/webm", buffer });
  await page.locator("#codes li").waitFor();
  assert.deepEqual(await texts(page), [HELLO.text]);
  await says(page, "1 code found.");
  const play = page.locator("#play");
  assert.equal(await play.textContent(), "Play again");
  await page.getByRole("button", { name: "Clear" }).click();
  await play.click();
  await page.locator("#codes li").waitFor();
  assert.equal(await play.textContent(), "Pause");
  await play.click();
  await page.getByRole("button", { name: "Play", exact: true }).waitFor();
  // The camera and the picture of a file take turns.
  await choose(page, bmp(drawn(OTHER, 5)));
  await page.locator("#codes li").nth(1).waitFor();
  assert.ok(await play.isHidden());
});

test("files that the browser can't show", async (t) => {
  const page = await open(t);
  const buffer = Buffer.from("not really");
  for (const [name, mimeType, text] of [
    ["broken.mp4", "video/mp4", "can't play this video"],
    ["broken.png", "image/png", "can't show this file"],
    ["notes.txt", "text/plain", "can't show this file"],
  ]) {
    await choose(page, { name, mimeType, buffer });
    await says(page, text);
  }
  await choose(page, bmp(drawn(HELLO, 5)));
  await says(page, "1 code found.");
});

test("a transparent vector graphic with a pixel for each module", async (t) => {
  const page = await open(t);
  const { data, width } = drawn(HELLO, 1);
  let squares = "";
  for (let i = 0; i < width * width; i++) {
    if (data[i * 4] === 0) squares += `M${i % width} ${Math.floor(i / width)}h1v1h-1z`;
  }
  const size = `width="${width}" height="${width}"`;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" ${size}><path d="${squares}"/></svg>`;
  await choose(page, { name: "code.svg", mimeType: "image/svg+xml", buffer: Buffer.from(svg) });
  await says(page, "1 code found.");
  assert.deepEqual(await texts(page), [HELLO.text]);
});

test("a photo with 48 megapixels", async (t) => {
  const page = await open(t);
  const file = await page.evaluate(async ({ data, width, height }) => {
    const canvas = new OffscreenCanvas(8000, 6000);
    const context = canvas.getContext("2d");
    context.fillStyle = "#bbb";
    context.fillRect(0, 0, 8000, 6000);
    context.drawImage(await createImageBitmap(new ImageData(new Uint8ClampedArray(data), width, height)), 7000, 5000);
    return [...new Uint8Array(await (await canvas.convertToBlob({ type: "image/jpeg" })).arrayBuffer())];
  }, plain(drawn(HELLO, 12)));
  await choose(page, { name: "photo.jpg", mimeType: "image/jpeg", buffer: Buffer.from(file) });
  await says(page, "1 code found.");
  const [x, y] = (await page.locator("#outlines path").last().getAttribute("d")).match(/[\d.]+/g).map(Number);
  assert.ok(Math.hypot(x - 7048, y - 5048) < 12, `${x}, ${y}`);
});

test("only web addresses become links, and markup stays text", async (t) => {
  const page = await open(t, "", { permissions: ["clipboard-read", "clipboard-write"] });
  const all = [LINK, WORDS, SCRIPT, MARKUP];
  for (const [i, s] of all.entries()) {
    await choose(page, bmp(drawn(s, 4)));
    await page.locator("#codes li").nth(i).waitFor();
  }
  assert.deepEqual(await texts(page), all.map(({ text }) => text).reverse());
  assert.equal(await page.locator("#codes :is(img, b)").count(), 0);
  const links = await page.locator("#codes a").evaluateAll((all) => all.map(({ href, rel }) => ({ href, rel })));
  assert.deepEqual(links, [{ href: "https://example.com/a?b=1&c=%3Cb%3E", rel: "noopener noreferrer" }]);
  await page.getByRole("button", { name: "Copy" }).first().click();
  await page.getByRole("button", { name: "Copied" }).waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), MARKUP.text);
});

test("a page whose scanner is broken says so", async (t) => {
  const page = await open(t, "empty");
  await page.route("**/scanner.wasm", (route) => route.fulfill({ body: "" }));
  await page.goto("/");
  await says(page, "can't be loaded");
  assert.ok(await page.locator("#camera").isDisabled());
});
