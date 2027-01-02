// The page: puts pictures from the camera and from files on the canvas, and shows what scanner.js reads in them.

import { Scanner } from "./scanner.js";

/** The longer side of the canvas. Larger videos are scaled down to it. Pictures are scanned in their own size. */
const MAX_SIDE = 1920;

const CAMERA_TROUBLE = {
  NotAllowedError: "This page isn't allowed to use the camera. Allow it in the browser's settings, or choose a file.",
  NotFoundError: "No camera was found. You can choose a file instead.",
  NotReadableError: "The camera can't be started. Maybe another program is using it.",
  OverconstrainedError: "This camera is gone.",
};
const LOOKING = "Looking for codes…";

const $ = (id) => document.getElementById(id);
const stage = $("stage");
const canvas = $("canvas");
const context = canvas.getContext("2d", { willReadFrequently: true });
const video = $("video");
const INVITATION = $("status").textContent;

// ── The stage ──────────────────────────────────────────────────────────────────────────────────

/** Goes up whenever something else comes on the stage, so that whatever was slower can tell that it's too late. */
let turn = 0;
/** The address of the file on the stage. */
let address;

const shows = (what) => stage.dataset.shows === what;

function say(text) {
  if ($("status").textContent !== text) $("status").textContent = text;
}

/** Clears the stage and says something instead. Returns the new turn. */
function clearStage(text) {
  for (const track of video.srcObject?.getTracks() ?? []) track.stop();
  video.srcObject = null;
  video.removeAttribute("src");
  video.load();
  URL.revokeObjectURL(address);
  canvas.width = canvas.height = 1;
  outline([]);
  stage.classList.remove("mirrored");
  put("nothing");
  say(text);
  return ++turn;
}

/** Says what is on the stage: "nothing", "picture", "camera" or "video". */
function put(what) {
  stage.dataset.shows = what;
  $("camera").textContent = what === "camera" ? "Stop camera" : "Use camera";
  $("play").hidden = what !== "video";
  $("switch").hidden = true;
}

/** Draws a picture of this size on the canvas, scaled to fit. With a shape, which is width / height, only its middle. */
function draw(source, width, height, scale, shape) {
  const w = Math.max(1, Math.round(width * scale));
  const h = Math.max(1, Math.round(height * scale));
  const columns = shape ? Math.min(w, Math.round(h * shape)) : w;
  const rows = shape ? Math.min(h, Math.round(w / shape)) : h;
  if (canvas.width !== columns) canvas.width = columns;
  if (canvas.height !== rows) canvas.height = rows;
  context.globalCompositeOperation = "copy";
  context.drawImage(source, (columns - w) >> 1, (rows - h) >> 1, w, h);
}

/** Draws lines around codes in a picture of this size. */
function outline(codes, width = 1, height = 1) {
  $("outlines").setAttribute("viewBox", `0 0 ${width} ${height}`);
  const lines = codes.map(({ corners }) => `M${corners.map(({ x, y }) => `${x} ${y}`).join("L")}Z`).join("");
  for (const path of $("outlines").children) path.setAttribute("d", lines);
}

/** All codes in a picture. One that the scanner fails on has none. */
function read(source, options) {
  try {
    return scanner.scan(source, options);
  } catch (error) {
    console.error(error);
    return [];
  }
}

/** Says how many different codes were found. */
function sumUp({ size }, where) {
  say(size === 0 ? `No code found in this ${where}.` : size === 1 ? "1 code found." : `${size} codes found.`);
}

// ── Pictures ───────────────────────────────────────────────────────────────────────────────────

async function openPicture(file) {
  const mine = clearStage("Opening the picture…");
  address = URL.createObjectURL(file);
  const image = new Image();
  image.src = address;
  const isPicture = await image.decode().then(() => true, () => false);
  if (mine !== turn) return;
  const { naturalWidth: width, naturalHeight: height } = image;
  if (!isPicture || !width || !height) {
    clearStage("This browser can't show this file. PNG and JPEG pictures work everywhere.");
    return;
  }
  // Vector graphics are often tiny, and can be drawn in any size.
  const isVector = file.type === "image/svg+xml";
  const fit = MAX_SIDE / Math.max(width, height);
  draw(image, width, height, isVector ? fit : Math.min(1, fit));
  put("picture");
  say(LOOKING);
  // Scanning can take a moment. Let the picture show first.
  await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
  if (mine !== turn) return;
  const source = isVector ? canvas : image;
  const codes = read(source, { thorough: true });
  // A paper that black and white can be seen on, if the picture is transparent.
  context.globalCompositeOperation = "destination-over";
  context.fillStyle = "#999";
  context.fillRect(0, 0, canvas.width, canvas.height);
  outline(codes, source.naturalWidth ?? source.width, source.naturalHeight ?? source.height);
  list(codes);
  sumUp(new Set(codes.map(keyOf)), "picture");
}

// ── Videos and the camera ──────────────────────────────────────────────────────────────────────

/** Calls `next` once, when the video shows its next frame. In older browsers, there may be no new one yet. */
function onFrame(next) {
  if (video.requestVideoFrameCallback) video.requestVideoFrameCallback(next);
  else requestAnimationFrame(next);
}

/** Draws each frame of the video on the canvas and scans it there, until something else comes on the stage. */
function watch() {
  const mine = turn;
  const found = new Set();
  /** Where in the video the latest frame was. */
  let time;
  let lastFound = 0;
  let nextThorough = 0;
  const step = () => {
    if (mine !== turn) return;
    const { videoWidth: width, videoHeight: height } = video;
    const now = performance.now();
    if (width && height && video.currentTime !== time) {
      time = video.currentTime;
      // The camera fills the stage. What doesn't fit isn't scanned, because nobody could see where that code is.
      const shape = shows("camera") ? canvas.clientWidth / canvas.clientHeight : undefined;
      draw(video, width, height, Math.min(1, MAX_SIDE / Math.max(width, height)), shape);
      // A thorough look takes longer. So it's only worth it now and then, as long as the quick ones find nothing.
      const thorough = now > nextThorough;
      const codes = read(canvas, { thorough });
      if (thorough) nextThorough = now + Math.max(1000, 10 * (performance.now() - now));
      if (codes.length) {
        lastFound = now;
        nextThorough = now + 1000;
        list(codes);
        for (const code of codes) found.add(keyOf(code));
      }
      // The lines stay for a moment, so that they don't flicker when a frame is blurred.
      if (codes.length || now - lastFound > 300) outline(codes, canvas.width, canvas.height);
      // The last frame can come after the event.
      if (shows("video") && video.ended) sumUp(found, "video");
    }
    onFrame(step);
  };
  onFrame(step);
  return found;
}

/** The codes that were found in the video on the stage. */
let inVideo;

function openVideo(file) {
  clearStage("Opening the video…");
  address = URL.createObjectURL(file);
  video.src = address;
  inVideo = watch();
  play();
}

/** Starts the video. If that isn't allowed, it stays paused. If the browser can't play it, there's an error event. */
function play() {
  video.play().catch(() => {});
}

video.addEventListener("loadedmetadata", () => {
  if (video.srcObject) return;
  // Without a picture, the browser only knows the format of the sound.
  if (!video.videoWidth) return cannotPlay();
  put("video");
  say(LOOKING);
});
video.addEventListener("error", cannotPlay);
function cannotPlay() {
  clearStage("This browser can't play this video. MP4 with H.264 and WebM work in most browsers.");
}

for (const event of ["loadedmetadata", "play", "pause", "ended"]) {
  video.addEventListener(event, () => {
    $("play").textContent = video.ended ? "Play again" : video.paused ? "Play" : "Pause";
  });
}
video.addEventListener("ended", () => sumUp(inVideo, "video"));
$("play").addEventListener("click", () => {
  if (!video.paused) return video.pause();
  say(LOOKING);
  play();
});

/** The camera to switch to. */
let otherCamera;

async function openCamera(deviceId) {
  if (!navigator.mediaDevices) {
    clearStage(isSecureContext ? "This browser doesn't let pages use the camera. You can choose a file instead."
      : "The camera only works on pages with https. You can choose a file instead.");
    return;
  }
  const mine = clearStage("Starting the camera…");
  const which = deviceId ? { deviceId: { exact: deviceId } } : { facingMode: "environment" };
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({
      video: { ...which, width: { ideal: 1280 }, height: { ideal: 720 } },
    });
  } catch (error) {
    if (mine === turn) clearStage(CAMERA_TROUBLE[error.name] ?? `The camera can't be used. (${error.message})`);
    return;
  }
  if (mine !== turn) {
    for (const track of stream.getTracks()) track.stop();
    return;
  }
  const [track] = stream.getVideoTracks();
  track.addEventListener("ended", () => mine === turn && clearStage(CAMERA_TROUBLE.OverconstrainedError));
  const settings = track.getSettings();
  // People expect to see themselves as in a mirror. Computers often don't say where their camera looks.
  const isFront = settings.facingMode ? settings.facingMode === "user" : matchMedia("(hover: hover)").matches;
  stage.classList.toggle("mirrored", isFront);
  video.srcObject = stream;
  put("camera");
  say("Point the camera at a code.");
  watch();
  play();
  if (document.hidden) return leave();
  const cameras = (await navigator.mediaDevices.enumerateDevices()).filter(({ kind }) => kind === "videoinput");
  if (mine !== turn || cameras.length < 2) return;
  const at = cameras.findIndex((camera) => camera.deviceId === settings.deviceId);
  otherCamera = cameras[(at + 1) % cameras.length].deviceId;
  $("switch").hidden = false;
  if (deviceId) $("switch").focus();
}

/** Nobody is looking: the camera goes off, and a video waits. */
function leave() {
  if (shows("camera")) clearStage("The camera was turned off while this page was hidden.");
  if (shows("video")) video.pause();
}

$("camera").addEventListener("click", () => {
  if (shows("camera")) clearStage(INVITATION);
  else openCamera();
});
$("switch").addEventListener("click", () => openCamera(otherCamera));
document.addEventListener("visibilitychange", () => document.hidden && leave());

// ── Files ──────────────────────────────────────────────────────────────────────────────────────

async function open(file) {
  // Files can be dropped and pasted before the scanner is there.
  try {
    await loading;
  } catch {
    return;
  }
  if (file.type.startsWith("video/")) openVideo(file);
  else openPicture(file);
}

$("choose").addEventListener("click", () => $("file").click());
$("file").addEventListener("change", () => {
  if ($("file").files.length) open($("file").files[0]);
  // So that the same file can be chosen again.
  $("file").value = "";
});
addEventListener("paste", (event) => {
  if (event.clipboardData.files.length) open(event.clipboardData.files[0]);
});
addEventListener("dragover", (event) => {
  event.preventDefault();
  stage.classList.add("over");
});
addEventListener("dragleave", (event) => {
  if (!event.relatedTarget) stage.classList.remove("over");
});
addEventListener("drop", (event) => {
  event.preventDefault();
  stage.classList.remove("over");
  if (event.dataTransfer.files.length) open(event.dataTransfer.files[0]);
});

// ── Codes ──────────────────────────────────────────────────────────────────────────────────────

/** For each code on the list, its element, and when and in which turn it was seen last. */
const listed = new Map();

const keyOf = (code) => JSON.stringify([code.text, code.sequence]);

/** Puts codes on top of the list, also those that come back after a while or in another picture. */
function list(codes) {
  const now = performance.now();
  for (const code of [...codes].reverse()) {
    const key = keyOf(code);
    const known = listed.get(key);
    const element = known?.element ?? elementFor(code);
    listed.set(key, { element, seen: now, turn });
    if (element === $("codes").firstElementChild || (known?.turn === turn && now - known.seen < 2000)) continue;
    const focused = document.activeElement;
    $("codes").prepend(element);
    // Elements lose the focus when they move.
    if (element.contains(focused)) focused.focus({ preventScroll: true });
    // Safari doesn't let the keyboard scroll a long text otherwise.
    const text = element.querySelector(".text");
    if (text.scrollHeight > text.clientHeight) text.tabIndex = 0;
  }
  $("clear").hidden = listed.size === 0;
}

function elementFor(code) {
  const element = $("code").content.firstElementChild.cloneNode(true);
  const text = element.querySelector(".text");
  const address = webAddress(code.text);
  const about = [`Version ${code.version}-${code.level}`];
  if (address) {
    const link = document.createElement("a");
    link.href = address;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.textContent = code.text;
    text.append(link);
    // The text can look like another address. The name of the site, as the browser writes it, can't.
    about.unshift(link.host);
  } else {
    text.textContent = code.text;
  }
  if (code.sequence) about.push(`part ${code.sequence.index + 1} of ${code.sequence.count}`);
  if (code.gs1) about.push("GS1");
  if (code.mirrored) about.push("mirrored");
  element.querySelector(".about").textContent = about.join(", ");
  element.querySelector("button").addEventListener("click", (event) => copy(event.target, code.text, text));
  return element;
}

/** The address, if the text is one that's safe to open, and nothing else. */
function webAddress(text) {
  if (!/^https?:\/\/\S+$/i.test(text.trim())) return null;
  try {
    return new URL(text.trim()).href;
  } catch {
    return null;
  }
}

async function copy(button, text, element) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    getSelection().selectAllChildren(element);
    say("The browser doesn't let this page copy. The text is selected, so that you can do it.");
    return;
  }
  button.textContent = "Copied";
  setTimeout(() => (button.textContent = "Copy"), 2000);
}

$("clear").addEventListener("click", () => {
  listed.clear();
  $("codes").replaceChildren();
  $("clear").hidden = true;
  $("results-title").focus();
});

// ── Start ──────────────────────────────────────────────────────────────────────────────────────

const loading = Scanner.load();
let scanner;
try {
  scanner = await loading;
  $("camera").disabled = $("choose").disabled = false;
} catch (error) {
  say(`The scanner can't be loaded. Try to reload the page. (${error.message})`);
}
