// Draws the game and passes input on. The rules and the physics are in game.wasm.

const PHASES = ["aim", "flight", "won", "over"];
const HEADER = 12;
const PER_BODY = 7;
const MAX_BODIES = 64;
const DOTS = 11;
const POINTS = 100;
const BEST_KEY = "gray-birds.best";

const $ = (id) => document.getElementById(id);
const canvas = $("field");
const ctx = canvas.getContext("2d");
const clamp = (x, lo, hi) => Math.min(Math.max(x, lo), hi);

// ── The Blood module ───────────────────────────────────────────────────────────────────────────

const response = await fetch("game.wasm");
const { instance } = await WebAssembly.instantiate(await response.arrayBuffer(), {});
const blood = instance.exports;
blood.__wasm_call_ctors?.();

const SNAPSHOT = HEADER + PER_BODY * MAX_BODIES;
const snapshotAt = blood.blood_alloc(SNAPSHOT * 8, 16) >>> 0;
const previewAt = blood.blood_alloc((DOTS + 1) * 16, 16) >>> 0;
// A fresh view each time, because the module's memory can move when it grows.
const numbers = (at, length) => new Float64Array(blood.memory.buffer, at, length);

let game;
let state;

function read() {
  const count = blood.gb_snapshot(game, snapshotAt, SNAPSHOT);
  const n = numbers(snapshotAt, SNAPSHOT);
  const bodies = [];
  for (let i = 0; i < count; i++) {
    const [bird, x, y, angle, hw, hh, toppled] = n.subarray(HEADER + i * PER_BODY);
    bodies.push({ bird: bird === 1, x, y, angle, hw, hh, toppled: toppled === 1 });
  }
  state = {
    phase: PHASES[n[0]], round: n[1], score: n[2], birds: n[3], standing: n[4], total: n[5],
    multiplier: n[6], flying: n[7] === 1, sling: { x: n[8], y: n[9] }, maxPull: n[10], minPull: n[11],
    bodies,
  };
}

function preview(x, y) {
  blood.gb_preview(x, y, previewAt, (DOTS + 1) * 2);
  const n = numbers(previewAt, (DOTS + 1) * 2);
  return Array.from({ length: DOTS + 1 }, (_, i) => ({ x: n[i * 2], y: n[i * 2 + 1] }));
}

// ── Camera ─────────────────────────────────────────────────────────────────────────────────────

const view = { width: 0, height: 0, ground: 0, scale: 0, left: 0 };
// The part of the field that must be visible, in metres. Set from each round's tower.
let frame = { left: -2.6, right: 15, top: 6 };

function frameTower() {
  const pieces = state.bodies.filter((b) => !b.bird);
  frame = {
    left: -2.6,
    right: Math.max(...pieces.map((p) => p.x + p.hw)) + 2.2,
    top: Math.max(...pieces.map((p) => p.y + p.hh)) + 0.8,
  };
}

function resize() {
  const ratio = Math.min(devicePixelRatio || 1, 3);
  view.width = canvas.clientWidth;
  view.height = canvas.clientHeight;
  canvas.width = Math.round(view.width * ratio);
  canvas.height = Math.round(view.height * ratio);
  ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
  aimCamera(1);
}

/** Moves the camera towards the current frame. `ease` 1 jumps there. */
function aimCamera(ease) {
  const { width, height } = view;
  const upright = height > width;
  const ground = height - (upright ? height * 0.24 : Math.max(52, height * 0.13));
  const scale = Math.min(width / (frame.right - frame.left), (ground - 64) / frame.top);
  // Spare width goes on both sides of the field.
  const left = frame.left - (width / scale - (frame.right - frame.left)) / 2;
  view.ground += (ground - view.ground) * ease;
  view.scale += (scale - view.scale) * ease;
  view.left += (left - view.left) * ease;
}

const sx = (x) => (x - view.left) * view.scale;
const sy = (y) => view.ground - y * view.scale;

// ── Input ──────────────────────────────────────────────────────────────────────────────────────

let drag = null;
// Whether the last input was a key, so the focus ring only shows when it helps.
let usedKeys = false;
let pull = null;
let trail = [];
const puffs = [];

/** Finger travel for a full pull. It stays comfortable even when the field is drawn small. */
const fullDrag = () => clamp(state.maxPull * view.scale, 110, 170);

function setPull(x, y) {
  const length = Math.hypot(x, y);
  const k = length > state.maxPull ? state.maxPull / length : 1;
  pull = { x: x * k, y: y * k };
}

const pullIsEnough = () => pull && Math.hypot(pull.x, pull.y) >= state.minPull;

function release() {
  if (pullIsEnough() && blood.gb_launch(game, pull.x, pull.y)) {
    trail = [];
    $("hint").classList.add("gone");
  }
  drag = null;
  pull = null;
}

canvas.addEventListener("pointerdown", (e) => {
  usedKeys = false;
  if (state.phase !== "aim" || drag || e.button !== 0) return;
  canvas.setPointerCapture(e.pointerId);
  drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
  pull = { x: 0, y: 0 };
});
canvas.addEventListener("pointermove", (e) => {
  if (drag?.id !== e.pointerId) return;
  const metres = state.maxPull / fullDrag();
  setPull((e.clientX - drag.x) * metres, (drag.y - e.clientY) * metres);
});
canvas.addEventListener("pointerup", (e) => {
  if (drag?.id === e.pointerId) release();
});
canvas.addEventListener("pointercancel", (e) => {
  if (drag?.id === e.pointerId) drag = pull = null;
});
canvas.addEventListener("contextmenu", (e) => e.preventDefault());

const ARROWS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, 1], ArrowDown: [0, -1] };
addEventListener("keydown", (e) => {
  usedKeys = true;
  if (state.phase !== "aim" || drag) return;
  if (ARROWS[e.key]) {
    const [x, y] = ARROWS[e.key];
    const step = e.shiftKey ? 0.01 : 0.04;
    const from = pull ?? { x: -1, y: -0.4 };
    setPull(from.x + x * step, from.y + y * step);
  } else if (e.key === " ") {
    release();
  } else if (e.key === "Escape") {
    pull = null;
  } else {
    return;
  }
  e.preventDefault();
});

// ── Drawing ────────────────────────────────────────────────────────────────────────────────────

const INK = "#1c1c1c";
const WOOD = ["#4a4a4a", "#5a5a5a", "#6b6b6b", "#525252", "#747474"];

function drawBackdrop() {
  const { width, height, ground, scale } = view;
  const sky = ctx.createLinearGradient(0, 0, 0, ground);
  sky.addColorStop(0, "#ececec");
  sky.addColorStop(1, "#fafafa");
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, width, ground);
  // Two rows of hills, wide enough for any screen.
  for (const [color, size, gap, shift] of [["#e2e2e2", 3.4, 7, 0], ["#d6d6d6", 2, 5, 2.5]]) {
    ctx.fillStyle = color;
    ctx.beginPath();
    const first = Math.floor(view.left / gap) - 1;
    for (let i = first; sx(i * gap - gap) < width; i++) {
      const x = sx(i * gap + shift);
      const r = size * scale * (1 + 0.25 * Math.sin(i * 2.3));
      ctx.moveTo(x + r * 1.6, ground);
      ctx.ellipse(x, ground, r * 1.6, r * 0.8, 0, 0, Math.PI, true);
    }
    ctx.fill();
  }
  ctx.fillStyle = "#3c3c3c";
  ctx.fillRect(0, ground, width, height - ground);
  ctx.fillStyle = "#2a2a2a";
  ctx.fillRect(0, ground, width, 3);
}

/** Dark pieces still have to fall. Pale ones are done. */
function drawPiece(b, index) {
  const w = b.hw * 2 * view.scale;
  const h = b.hh * 2 * view.scale;
  ctx.save();
  ctx.translate(sx(b.x), sy(b.y));
  ctx.rotate(-b.angle);
  ctx.beginPath();
  ctx.roundRect(-w / 2, -h / 2, w, h, Math.min(3, view.scale * 0.05));
  ctx.fillStyle = b.toppled ? "#d0d0d0" : WOOD[index % WOOD.length];
  ctx.fill();
  ctx.lineWidth = Math.max(1, view.scale * 0.035);
  ctx.strokeStyle = b.toppled ? "#9a9a9a" : INK;
  ctx.stroke();
  // Grain along the longer side.
  ctx.globalAlpha = 0.35;
  ctx.beginPath();
  for (const k of [-0.2, 0.22]) {
    if (w > h) {
      ctx.moveTo(-w * 0.42, h * k);
      ctx.lineTo(w * 0.42, h * k);
    } else {
      ctx.moveTo(w * k, -h * 0.42);
      ctx.lineTo(w * k, h * 0.42);
    }
  }
  ctx.stroke();
  ctx.restore();
}

function drawBird(x, y, angle, radius) {
  const r = radius * view.scale;
  ctx.save();
  ctx.translate(sx(x), sy(y));
  ctx.rotate(-angle);
  const shape = (color, draw) => {
    ctx.fillStyle = color;
    ctx.beginPath();
    draw();
    ctx.fill();
  };
  // Tail, body, belly, wing, beak, eye.
  shape(INK, () => {
    ctx.moveTo(-r * 0.7, -r * 0.35);
    ctx.lineTo(-r * 1.45, -r * 0.45);
    ctx.lineTo(-r * 1.3, r * 0.1);
    ctx.lineTo(-r * 0.7, r * 0.35);
  });
  shape(INK, () => ctx.arc(0, 0, r, 0, Math.PI * 2));
  shape("#bdbdbd", () => ctx.ellipse(r * 0.15, r * 0.52, r * 0.62, r * 0.4, 0, 0, Math.PI * 2));
  shape("#5c5c5c", () => ctx.ellipse(-r * 0.4, r * 0.08, r * 0.42, r * 0.26, 0.4, 0, Math.PI * 2));
  shape("#8c8c8c", () => {
    ctx.moveTo(r * 0.8, -r * 0.28);
    ctx.lineTo(r * 1.45, r * 0.02);
    ctx.lineTo(r * 0.8, r * 0.26);
  });
  shape("#fff", () => ctx.arc(r * 0.42, -r * 0.32, r * 0.3, 0, Math.PI * 2));
  shape(INK, () => ctx.arc(r * 0.52, -r * 0.3, r * 0.13, 0, Math.PI * 2));
  ctx.restore();
}

function line(color, width, points) {
  ctx.strokeStyle = color;
  ctx.lineWidth = width * view.scale;
  ctx.lineCap = ctx.lineJoin = "round";
  ctx.beginPath();
  points.forEach(([x, y], i) => (i ? ctx.lineTo(sx(x), sy(y)) : ctx.moveTo(sx(x), sy(y))));
  ctx.stroke();
}

function dots(points, color, size) {
  ctx.fillStyle = color;
  points.forEach((p, i) => {
    ctx.beginPath();
    ctx.arc(sx(p.x), sy(p.y), size(i), 0, Math.PI * 2);
    ctx.fill();
  });
}

function drawSling() {
  const { x, y } = state.sling;
  const path = pull && preview(pull.x, pull.y);
  const at = path ? path[0] : { x, y };
  const loaded = state.phase === "aim" && state.birds > 0;
  if (path && pullIsEnough()) {
    dots(path.slice(1), INK, (i) => Math.max(1.5, view.scale * 0.075 * (1 - i / (DOTS * 1.4))));
  }
  // Far band and post, then the bird, then the near ones.
  const length = pull ? Math.hypot(pull.x, pull.y) : 0;
  const behind = length > 0.01 ? [pull.x / length, pull.y / length] : [-1, 0];
  const back = [at.x + behind[0] * 0.3, at.y + behind[1] * 0.3];
  // Looks where it will fly, and stays upright when pulled the wrong way.
  const angle = pull?.x < 0 ? Math.atan2(-pull.y, -pull.x) : 0;
  line("#8a8a8a", 0.17, [[x + 0.02, 0.95], [x + 0.3, y + 0.12]]);
  if (loaded) line("#555", 0.09, [[x + 0.3, y], back]);
  if (loaded) drawBird(at.x, at.y, angle, 0.32);
  if (loaded) line("#333", 0.09, [back, [x - 0.3, y]]);
  else line("#333", 0.09, [[x - 0.3, y], [x + 0.3, y]]);
  line("#6e6e6e", 0.2, [[x, 0], [x, 0.9], [x - 0.3, y + 0.12]]);
  // The birds waiting their turn. The next one is already on the sling.
  const waiting = state.birds - (loaded ? 1 : 0);
  for (let i = 0; i < waiting; i++) drawBird(x - 0.7 - i * 0.48, 0.2, 0, 0.2);
}

function drawFlight() {
  const bird = state.bodies.find((b) => b.bird);
  if (!bird) return;
  const last = trail.at(-1);
  if (!last || Math.hypot(bird.x - last.x, bird.y - last.y) > 0.6) trail.push({ x: bird.x, y: bird.y });
  drawBird(bird.x, bird.y, bird.angle, bird.hw);
  if (sy(bird.y) < -bird.hw * view.scale) {
    // Above the screen: point at it.
    const x = clamp(sx(bird.x), 12, view.width - 12);
    ctx.fillStyle = INK;
    ctx.beginPath();
    ctx.moveTo(x, 58);
    ctx.lineTo(x - 8, 72);
    ctx.lineTo(x + 8, 72);
    ctx.fill();
  }
}

function drawPuffs(seconds) {
  for (let i = puffs.length - 1; i >= 0; i--) {
    const p = puffs[i];
    p.age += seconds;
    if (p.age > 0.5) {
      puffs.splice(i, 1);
      continue;
    }
    const t = p.age / 0.5;
    ctx.globalAlpha = 0.5 * (1 - t);
    ctx.fillStyle = "#a8a8a8";
    for (let k = 0; k < 6; k++) {
      const a = k * 1.05 + p.x;
      ctx.beginPath();
      ctx.arc(sx(p.x + Math.cos(a) * t * 0.7), sy(p.y + Math.sin(a) * t * 0.5), view.scale * 0.16 * (1 - t * 0.5), 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
  }
}

function draw(seconds) {
  drawBackdrop();
  dots(trail, "#b0b0b0", () => Math.max(1, view.scale * 0.045));
  const pieces = state.bodies.filter((b) => !b.bird);
  pieces.forEach(drawPiece);
  drawSling();
  drawFlight();
  drawPuffs(seconds);
}

// ── Score and messages ─────────────────────────────────────────────────────────────────────────

let best = 0;
try {
  best = Number(localStorage.getItem(BEST_KEY)) || 0;
} catch {
  // Private browsing can block storage. The best score then lasts until the page closes.
}

function keepBest() {
  if (state.score <= best) return false;
  best = state.score;
  try {
    localStorage.setItem(BEST_KEY, String(best));
  } catch {}
  return true;
}

const number = (n) => n.toLocaleString("en");
const setText = (id, text) => {
  if ($(id).textContent !== text) $(id).textContent = text;
};

function drawScore() {
  setText("round", `Round ${state.round}`);
  setText("standing", `${state.standing} of ${state.total} standing`);
  setText("score", number(state.score));
  setText("best", `Best ${number(Math.max(best, state.score))}`);
  const label = `${state.birds} of 5 birds left`;
  if ($("birds").ariaLabel !== label) {
    $("birds").ariaLabel = label;
    $("birds").replaceChildren(...Array.from({ length: 5 }, (_, i) => {
      const dot = document.createElement("i");
      dot.className = i < state.birds ? "ready" : "";
      return dot;
    }));
  }
}

function showResult() {
  const isBest = keepBest();
  if (state.phase === "won") {
    const base = state.total * POINTS;
    $("result-title").textContent = `Round ${state.round} cleared`;
    $("result-text").textContent = state.multiplier > 1
      ? `${number(base)} × ${state.multiplier} for ${state.birds} unused ${state.birds === 1 ? "bird" : "birds"}`
      : "No birds left over, so no multiplier";
    $("result-score").textContent = `+${number(base * state.multiplier)}`;
    $("result-button").textContent = "Next round";
  } else {
    $("result-title").textContent = "Game over";
    $("result-text").textContent = `${state.standing} ${state.standing === 1 ? "piece" : "pieces"} left standing in round ${state.round}`;
    $("result-score").textContent = `${number(state.score)}${isBest ? " – new best!" : ""}`;
    $("result-button").textContent = "Play again";
  }
  $("result").hidden = false;
  $("result-button").focus({ preventScroll: true, focusVisible: usedKeys });
}

$("result-button").addEventListener("click", () => {
  if (state.phase === "won") blood.gb_next_round(game);
  else newGame();
  $("result").hidden = true;
  startRound();
  canvas.focus({ preventScroll: true });
});

// ── Main loop ──────────────────────────────────────────────────────────────────────────────────

let ended = 0;
let down = new Set();

function newGame() {
  if (game !== undefined) blood.gb_free(game);
  // `?seed=7` replays the same towers.
  const seed = new URLSearchParams(location.search).get("seed");
  game = blood.gb_new(seed === null ? crypto.getRandomValues(new Uint32Array(1))[0] : Number(seed) >>> 0);
}

function startRound() {
  read();
  frameTower();
  trail = [];
  puffs.length = 0;
  ended = 0;
  down = new Set();
}

let before = performance.now();
function tick(now) {
  const seconds = Math.min((now - before) / 1000, 0.1);
  before = now;
  blood.gb_advance(game, seconds);
  read();
  state.bodies.forEach((b, i) => {
    if (b.toppled && !down.has(i)) {
      down.add(i);
      puffs.push({ x: b.x, y: b.y, age: 0 });
    }
  });
  aimCamera(1 - Math.exp(-seconds * 6));
  draw(seconds);
  drawScore();
  if (state.phase === "won" || state.phase === "over") {
    // Let the last pieces land before covering them.
    ended += seconds;
    if (ended > 1.2 && $("result").hidden) showResult();
  }
  requestAnimationFrame(tick);
}

newGame();
startRound();
resize();
new ResizeObserver(resize).observe(canvas);
requestAnimationFrame(tick);
