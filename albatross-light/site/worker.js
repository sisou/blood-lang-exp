// Runs the client (albatross-light.wasm) and its WebSockets. The page does the rest, see app.js.
//
// The program never waits. It is told what has happened, and then `alb_step` does what is due and says when it wants to
// be called again. What it wants from us comes in one buffer, wish after wish: how many bytes follow (4 bytes, the
// highest first), the kind (1), the number of a WebSocket (4), and the content. See web/wishes.blood.

const DIAL = 1, SEND = 2, HANG_UP = 3, TELL = 4;

// Reasons for `alb_closed` besides the codes of close events.
const NEVER_OPENED = 0, TOO_SLOW = 1;
const OPEN_LIMIT = 15000;
// How many bytes of a message the program gets at a time: as many as the command line program reads at once.
const PIECE = 65536;

const NETWORKS = { mainnet: 0, testnet: 1, unit: 2 };

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let wasm = null;
let app = 0n;
let hasFailed = false;

// The WebSockets that the client counts as open or opening, by their numbers.
const sockets = new Map();

const ready = load();

async function load() {
  const url = new URL('albatross-light.wasm', self.location.href);
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {}).catch(async () => {
    // Some servers don't know the type of such files.
    const response = await fetch(url);
    if (!response.ok) throw new Error(`albatross-light.wasm: ${response.status}`);
    return WebAssembly.instantiate(await response.arrayBuffer(), {});
  });
  wasm = instance.exports;
  wasm.__wasm_call_ctors?.();
  app = wasm.alb_new();
}

// Calls `use` with the place and the length of these bytes in the program's memory, and overwrites them after that.
function lend(pieces, use) {
  const lent = pieces.map((piece) => {
    const bytes = typeof piece === 'string' ? encoder.encode(piece) : piece;
    if (bytes.length === 0) return [0, 0];
    const at = wasm.blood_alloc(bytes.length, 16) >>> 0;
    if (at === 0) throw new Error('out of memory');
    new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
    return [at, bytes.length];
  });
  const result = use(...lent.flat());
  for (const [at, length] of lent) {
    if (length === 0) continue;
    new Uint8Array(wasm.memory.buffer, at, length).fill(0);
    wasm.blood_free(at, length);
  }
  return result;
}

const random = (length) => crypto.getRandomValues(new Uint8Array(length));

// After a trap nothing in the program's memory counts any more.
function guarded(act) {
  if (hasFailed) return;
  try {
    act();
  } catch (error) {
    hasFailed = true;
    clearTimeout(timer);
    for (const socket of sockets.values()) socket.close();
    sockets.clear();
    postMessage({ tell: 'crash', text: String(error?.message ?? error) });
  }
}

// ---- When to do something

let timer = 0;
let isSoon = false;
const channel = new MessageChannel();
channel.port1.onmessage = () => {
  isSoon = false;
  guarded(step);
};

// Lets everything that has arrived in the meantime come first. A timer would wait for some milliseconds.
function stepSoon() {
  if (isSoon) return;
  isSoon = true;
  channel.port2.postMessage(0);
}

function step() {
  clearTimeout(timer);
  const now = performance.now();
  const wait = wasm.alb_step(app, now, Date.now());
  doWishes();
  if (wait < 0) return;
  const left = now + wait - performance.now();
  if (left <= 0) stepSoon();
  else timer = setTimeout(() => guarded(step), Math.min(Math.ceil(left), 2 ** 31 - 1));
}

function doWishes() {
  const length = wasm.alb_ready(app) >>> 0;
  if (length === 0) return;
  const at = wasm.blood_alloc(length, 16) >>> 0;
  if (at === 0) throw new Error('out of memory');
  wasm.alb_take(app, at, length);
  const wishes = new Uint8Array(wasm.memory.buffer, at, length).slice();
  wasm.blood_free(at, length);
  const view = new DataView(wishes.buffer);
  for (let i = 0; i < length;) {
    const end = i + 4 + view.getUint32(i);
    const id = view.getUint32(i + 5);
    const content = wishes.subarray(i + 9, end);
    switch (view.getUint8(i + 4)) {
      case DIAL: dial(id, decoder.decode(content)); break;
      case SEND: sockets.get(id)?.send(content); break;
      case HANG_UP: hangUp(id); break;
      case TELL: postMessage(JSON.parse(decoder.decode(content))); break;
    }
    i = end;
  }
}

// ---- WebSockets

function dial(id, url) {
  let socket;
  try {
    socket = new WebSocket(url);
  } catch {
    // For example, a page that came over https can't open a WebSocket without encryption.
    queueMicrotask(() => ended(id, NEVER_OPENED, socket));
    sockets.set(id, undefined);
    return;
  }
  sockets.set(id, socket);
  socket.binaryType = 'arraybuffer';
  let isOpen = false;
  const limit = setTimeout(() => {
    ended(id, TOO_SLOW, socket);
    socket.close();
  }, OPEN_LIMIT);
  socket.onopen = () => {
    clearTimeout(limit);
    if (sockets.get(id) !== socket) return;
    isOpen = true;
    guarded(() => lend([random(128)], (at, length) =>
      wasm.alb_opened(app, performance.now(), Date.now(), id, at, length)));
    stepSoon();
  };
  socket.onmessage = ({ data }) => {
    if (sockets.get(id) !== socket || typeof data === 'string') return;
    // A node decides how long its message is, so the program gets it in pieces and needs no room for all of it. It can
    // be done with the node after any of them, and doesn't look at the rest then.
    const bytes = new Uint8Array(data);
    guarded(() => {
      for (let from = 0; from < bytes.length; from += PIECE) {
        const isHeard = lend([bytes.subarray(from, from + PIECE)], (at, length) =>
          wasm.alb_received(app, performance.now(), Date.now(), id, at, length));
        if (!isHeard) break;
      }
    });
    stepSoon();
  };
  socket.onclose = ({ code }) => {
    clearTimeout(limit);
    ended(id, isOpen ? code : NEVER_OPENED, socket);
  };
}

function ended(id, why, socket) {
  if (!sockets.has(id) || sockets.get(id) !== socket) return;
  sockets.delete(id);
  guarded(() => wasm.alb_closed(app, performance.now(), Date.now(), id, why));
  stepSoon();
}

function hangUp(id) {
  const socket = sockets.get(id);
  sockets.delete(id);
  socket?.close(1000);
}

// ---- What the page wants. `job` is a new number for each command, and comes back with its answers.

const orders = {
  open({ network, genesis, nodes, kept, isFresh }) {
    const seed = new DataView(random(8).buffer).getBigUint64(0);
    lend([genesis ?? '', nodes, kept], (g, gl, n, nl, k, kl) =>
      wasm.alb_open(app, performance.now(), Date.now(), NETWORKS[network], g, gl, n, nl, k, kl, isFresh ? 1 : 0, seed));
  },
  account({ job, addresses }) {
    lend([addresses], (at, length) => wasm.alb_account(app, performance.now(), Date.now(), job, at, length));
  },
  history({ job, address, count }) {
    lend([address], (at, length) => wasm.alb_history(app, performance.now(), Date.now(), job, at, length, count));
  },
  transaction({ job, hash }) {
    lend([hash], (at, length) => wasm.alb_transaction(app, performance.now(), Date.now(), job, at, length));
  },
  send({ job, to, amount, fee, message, isRealMoney }) {
    lend([to, amount, fee, message], (...places) =>
      wasm.alb_pay(app, performance.now(), Date.now(), job, ...places, isRealMoney ? 1 : 0));
  },
  status({ job }) { wasm.alb_status(app, performance.now(), Date.now(), job); },
  answer({ job, isYes }) { wasm.alb_answer(app, performance.now(), Date.now(), job, isYes ? 1 : 0); },
  stop({ job }) { wasm.alb_stop(app, performance.now(), Date.now(), job); },
  useKey({ file }) {
    const bytes = new Uint8Array(file);
    lend([bytes], (at, length) => wasm.alb_use_key(app, performance.now(), Date.now(), at, length));
    bytes.fill(0);
  },
  forgetKey() { wasm.alb_forget_key(app, performance.now(), Date.now()); },
  makeKey() {
    const seed = random(32);
    const file = new Uint8Array(65);
    lend([seed, file], (from, fromLength, at, length) => {
      wasm.alb_make_key(from, fromLength, at, length);
      file.set(new Uint8Array(wasm.memory.buffer, at, length));
    });
    seed.fill(0);
    postMessage({ tell: 'newKey', file: file.buffer }, [file.buffer]);
  },
  // Ends all commands, says goodbye to the nodes, and tells the page that it can end this worker.
  leave() {
    wasm.alb_stop_all(app, performance.now(), Date.now());
    doWishes();
    for (const id of [...sockets.keys()]) hangUp(id);
    clearTimeout(timer);
    postMessage({ tell: 'left' });
  },
};

self.onmessage = async ({ data }) => {
  try {
    await ready;
  } catch (error) {
    if (!hasFailed) postMessage({ tell: 'over', text: `the program can’t be loaded: ${error.message}` });
    hasFailed = true;
    return;
  }
  guarded(() => {
    orders[data.order](data);
    if (data.order !== 'leave') {
      doWishes();
      stepSoon();
    }
  });
};
