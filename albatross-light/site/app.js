// The page: it hands the user's commands to the client in worker.js, and shows what comes back.
//
// Each command gets a card with its answers. A card stays open as long as something in it can still change.

const $ = (id) => document.getElementById(id);

const make = (tag, className, text) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
};

const NAMES = { testnet: 'Testnet', mainnet: 'Mainnet', unit: 'Your own' };

// What the browser keeps for the next visit. The client checks all of it before it uses it.
const store = {
  get(name) {
    try { return localStorage.getItem(`albatross-light.${name}`) ?? ''; } catch { return ''; }
  },
  set(name, text) {
    try {
      if (text === '') localStorage.removeItem(`albatross-light.${name}`);
      else localStorage.setItem(`albatross-light.${name}`, text);
    } catch { /* Then the next visit starts from the beginning. */ }
  },
};

let worker = null;
let network = 'testnet';
let isLeaving = false;
let lastJob = 0;
const jobs = new Map();
// The time of the first block that the client had, to tell how far it has come since.
let startTime = 0;

// ---- Connecting

$('connect').addEventListener('change', () => {
  $('own').hidden = chosenNetwork() !== 'unit';
  if (chosenNetwork() === 'unit') $('more').open = true;
});

const chosenNetwork = () => document.querySelector('input[name=network]:checked').value;

$('connect').addEventListener('submit', async (event) => {
  event.preventDefault();
  if (worker) return;
  network = chosenNetwork();
  const file = $('genesis').files[0];
  const mine = new Worker('worker.js');
  worker = mine;
  isLeaving = false;
  startTime = 0;
  worker.onmessage = ({ data }) => { if (worker === mine) tellers[data.tell]?.(data); };
  worker.onerror = (event) => { if (worker === mine) tellers.crash({ text: event.message || 'the program can’t be loaded' }); };
  showConnected(true);
  const genesis = network === 'unit' && file ? new Uint8Array(await file.arrayBuffer()) : null;
  if (worker !== mine) return;
  order('open', { network, genesis, nodes: $('nodes').value, kept: store.get(`kept.${network}`), isFresh: $('fresh').checked });
  showUnfinished();
});

$('disconnect').addEventListener('click', () => {
  if (!worker) return;
  if (hasPayment() && !confirm('A payment isn’t final yet. It can still arrive, but this page won’t follow it any more. Disconnect?')) return;
  // If the client can't even do that, it isn't worth waiting for.
  if (isLeaving) return disconnected();
  isLeaving = true;
  $('state-text').textContent = 'disconnecting';
  order('leave');
});

function disconnected() {
  worker?.terminate();
  worker = null;
  // Nobody has told what has become of these.
  for (const job of [...jobs.values()]) job.end(job.isSigned ? 3 : 1);
  showKey(null);
  showConnected(false);
}

function order(name, details = {}, transfer = []) {
  worker?.postMessage({ order: name, ...details }, transfer);
}

function showConnected(isConnected) {
  $('connect').hidden = isConnected;
  $('state').hidden = !isConnected;
  $('commands').hidden = !isConnected;
  if (!isConnected) return;
  $('log').replaceChildren();
  $('log-panel').hidden = false;
  $('state-text').textContent = 'connecting';
  $('dot').className = 'dot';
  $('progress').hidden = $('hint').hidden = true;
  $('figure-network').textContent = NAMES[network];
  for (const name of ['head', 'time', 'final', 'nodes']) $(`figure-${name}`).textContent = '–';
  $('real-money').hidden = network !== 'mainnet';
  $('send').elements.isRealMoney.checked = false;
}

// ---- What the client tells

const number = new Intl.NumberFormat('en');
const time = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'medium' });

const tellers = {
  state(state) {
    if (isLeaving) return;
    $('state-text').textContent = STATUS[state.status] ?? state.text;
    $('state-text').title = state.text;
    $('dot').className = `dot ${state.status}`;
    $('figure-nodes').textContent = number.format(state.nodes);
    // Before that there is only the genesis block, even if the client starts from a later one.
    const hasBlock = state.status !== 'connecting';
    if (hasBlock) {
      $('figure-head').textContent = `${number.format(state.head)} in epoch ${number.format(state.epoch)}`;
      $('figure-time').textContent = time.format(state.time);
      $('figure-final').textContent = number.format(state.final_head);
    }
    const isCatchingUp = state.status === 'syncing';
    $('progress').hidden = !isCatchingUp;
    $('hint').hidden = !isCatchingUp || state.resumed;
    if (isCatchingUp) {
      startTime ||= state.time;
      const all = Date.now() - startTime;
      const share = all > 0 ? Math.min(1, Math.max(0, (state.time - startTime) / all)) : 1;
      $('progress-bar').style.width = `${share * 100}%`;
      $('progress').setAttribute('aria-valuenow', Math.round(share * 100));
    }
  },
  page({ job, lines, hash }) { jobs.get(job)?.page(lines, hash); },
  note({ job, text }) { jobs.get(job)?.remark('note', text); },
  problem({ job, text }) { jobs.get(job)?.remark('problem', text); },
  question({ job, text }) { jobs.get(job)?.ask(text); },
  done({ job: id, status, is_final: isFinal }) {
    const job = jobs.get(id);
    if (!job) return;
    job.end(status);
    // Then it is certain what has become of a payment. A lookup says so itself: its first page can be the final one.
    if (job.isSigned ? status !== 3 : job.name === 'transaction' && isFinal) {
      unfinished.remove(job.hash);
      if (document.querySelector('.unfinished')) showUnfinished();
    }
  },
  log({ text }) { addToLog(text); },
  keep({ network: name, text }) { store.set(`kept.${name}`, text); },
  key({ address, problem }) { showKey(address, problem); },
  newKey({ file }) { saveKey(file); },
  over({ text }) {
    failed(`The client has stopped: ${text}`);
  },
  crash({ text }) {
    for (const job of jobs.values()) {
      job.remark('problem', job.isSigned
        ? 'the program has failed, so nobody follows this payment any more: it can still arrive until its last block '
          + 'is final, so don’t send it again before that, and look up its hash then'
        : 'the program has failed');
    }
    failed(`The program has failed, which is a mistake in it: ${text}`);
  },
  left() { disconnected(); },
};

const STATUS = {
  connecting: 'waiting for nodes', syncing: 'catching up', waiting: 'too few nodes agree to be sure',
  stalled: 'the latest block is more than a minute old', synced: 'up to date',
};

function failed(text) {
  const card = make('article', 'card failed');
  card.append(make('p', 'problem', text));
  $('output').prepend(card);
  disconnected();
}

function addToLog(text) {
  const log = $('log');
  const line = make('li');
  line.append(make('time', '', new Date().toLocaleTimeString()), ` ${text}`);
  log.append(line);
  while (log.children.length > 500) log.firstChild.remove();
}

// ---- Commands

for (const button of document.querySelectorAll('[data-form]')) {
  button.addEventListener('click', () => {
    const isOpen = button.getAttribute('aria-expanded') === 'true';
    openForm(isOpen ? null : button.dataset.form);
  });
}

function openForm(name) {
  for (const button of document.querySelectorAll('[data-form]')) {
    const isMine = button.dataset.form === name;
    button.setAttribute('aria-expanded', isMine);
    $(button.dataset.form).hidden = !isMine;
  }
  if (name) $(name).querySelector('input:not([type=file], [type=checkbox]), textarea').focus();
}

const short = (text) => text.trim().replace(/\s+/g, ' ');

$('account').addEventListener('submit', (event) => {
  event.preventDefault();
  const addresses = event.target.elements.addresses.value;
  start('account', `account ${short(addresses)}`, { addresses });
});

$('history').addEventListener('submit', (event) => {
  event.preventDefault();
  const { address, count } = event.target.elements;
  start('history', `history --count ${Number(count.value)} ${short(address.value)}`, {
    address: address.value, count: Math.min(Number(count.value), 2 ** 32 - 1),
  });
});

$('transaction').addEventListener('submit', (event) => {
  event.preventDefault();
  const hash = event.target.elements.hash.value;
  start('transaction', `transaction ${short(hash)}`, { hash });
});

$('status-button').addEventListener('click', () => start('status', 'status'));

$('send').addEventListener('submit', (event) => {
  event.preventDefault();
  const { to, amount, fee, message, isRealMoney } = event.target.elements;
  start('send', `send ${short(amount.value)} NIM to ${short(to.value)}`, {
    to: to.value, amount: amount.value, fee: fee.value, message: message.value, isRealMoney: isRealMoney.checked,
  });
});

function start(name, title, details = {}) {
  if (!worker || isLeaving) return;
  lastJob += 1;
  const job = new Job(lastJob, name, title);
  jobs.set(lastJob, job);
  $('output').prepend(job.card);
  reveal(job.card);
  order(name, { job: lastJob, ...details });
}

const isCalm = matchMedia('(prefers-reduced-motion: reduce)');
const reveal = (node) => node.scrollIntoView({ block: 'nearest', behavior: isCalm.matches ? 'auto' : 'smooth' });

const RESULTS = { 0: ['done', 'done'], 1: ['failed', 'failed'], 3: ['unsure', 'not known'] };

class Job {
  constructor(id, name, title) {
    this.id = id;
    this.name = name;
    this.hash = '';
    this.isSigned = false;
    this.card = make('article', 'card');
    const head = make('header');
    this.chip = make('span', 'chip working', 'working');
    this.button = make('button', 'small', 'Stop');
    this.button.type = 'button';
    this.button.addEventListener('click', () => {
      if (!jobs.has(id)) return this.card.remove();
      if (this.isSigned && !confirm('The payment can still arrive, but this page won’t follow it any more. Stop?')) return;
      order('stop', { job: id });
    });
    head.append(make('h3', '', title), this.chip, this.button);
    this.body = make('div', 'body');
    this.body.setAttribute('aria-live', 'polite');
    this.card.append(head, this.body);
  }

  // `hash` is that of the transaction that the lines are about, if they are about one.
  page(lines, hash) {
    const table = make('div', 'lines');
    for (const { label, text } of lines) {
      if (label === undefined && text === '') {
        table.append(make('div', 'gap'));
        continue;
      }
      if (label !== undefined) table.append(make('span', 'label', label));
      const value = make('span', label === undefined ? 'text whole' : 'text');
      value.append(...withLinks(text));
      table.append(value);
    }
    this.body.append(table);
    if (hash) this.hash = hash;
    if (hash && this.name === 'send') this.sign();
    if (this.name === 'send' && this.isSigned) this.show('following', 'waiting for the network');
    else if (this.name !== 'status') this.show('working', 'not final yet');
  }

  remark(kind, text) { this.body.append(make('p', kind, text)); }

  // The hash comes before anybody else has the payment. From now on it must not get lost.
  sign() {
    this.isSigned = true;
    unfinished.add(this.hash);
  }

  ask(text) {
    this.question?.remove();
    this.question = make('div', 'question');
    const [yes, no] = [make('button', 'primary', 'Yes, send it'), make('button', '', 'No')];
    for (const [button, isYes] of [[yes, true], [no, false]]) {
      button.type = 'button';
      button.addEventListener('click', () => {
        this.answered();
        order('answer', { job: this.id, isYes });
      });
    }
    this.question.append(make('p', '', text), yes, no);
    this.body.append(this.question);
    this.show('asking', 'needs an answer');
    reveal(this.card);
  }

  answered() {
    this.question?.remove();
    this.question = null;
    this.show('working', 'working');
  }

  show(kind, text) {
    this.chip.className = `chip ${kind}`;
    this.chip.textContent = text;
  }

  end(status) {
    if (!jobs.delete(this.id)) return;
    this.question?.remove();
    const [kind, text] = RESULTS[status] ?? RESULTS[1];
    this.show(kind, text);
    this.button.textContent = 'Close';
  }
}

// Texts with buttons for what can be looked up.
function withLinks(text) {
  const parts = [];
  let from = 0;
  for (const match of text.matchAll(/\bNQ\d\d(?: [0-9A-Z]{4}){8}\b|\b[0-9a-f]{64}\b/g)) {
    parts.push(text.slice(from, match.index));
    const isHash = match[0].length === 64;
    const link = make('button', 'link', match[0]);
    link.type = 'button';
    link.title = isHash ? 'Look up this transaction' : 'Look up this address';
    link.addEventListener('click', () => {
      if (!worker) return;
      const name = isHash ? 'transaction' : $('history').hidden ? 'account' : 'history';
      $(name).elements[{ account: 'addresses', history: 'address', transaction: 'hash' }[name]].value = match[0];
      openForm(name);
    });
    parts.push(link);
    from = match.index + match[0].length;
  }
  parts.push(text.slice(from));
  return parts;
}

// ---- Payments that weren't final when somebody looked the last time

const unfinished = {
  list() {
    const text = store.get(`payments.${network}`);
    return text.split(' ').filter((hash) => /^[0-9a-f]{64}$/.test(hash));
  },
  add(hash) { store.set(`payments.${network}`, [...new Set([...this.list(), hash])].join(' ')); },
  remove(hash) { store.set(`payments.${network}`, this.list().filter((other) => other !== hash).join(' ')); },
};

const hasPayment = () => [...jobs.values()].some((job) => job.isSigned);

addEventListener('beforeunload', (event) => { if (hasPayment()) event.preventDefault(); });

function showUnfinished() {
  document.querySelector('.unfinished')?.remove();
  const hashes = unfinished.list();
  if (hashes.length === 0) return;
  const card = make('article', 'card unfinished');
  card.append(make('p', '', 'This page didn’t see the end of these payments. Look them up before you send one again:'));
  for (const hash of hashes) {
    const line = make('div', 'payment');
    const [look, forget] = [make('button', 'small', 'Look up'), make('button', 'small', 'Forget')];
    look.type = forget.type = 'button';
    look.addEventListener('click', () => start('transaction', `transaction ${hash}`, { hash }));
    forget.addEventListener('click', () => {
      unfinished.remove(hash);
      line.remove();
      if (!card.querySelector('.payment')) card.remove();
    });
    line.append(make('code', '', hash), look, forget);
    card.append(line);
  }
  $('output').prepend(card);
}

// ---- The key

$('open-key').addEventListener('click', () => $('key-file').click());

$('key-file').addEventListener('change', async ({ target }) => {
  const file = target.files[0];
  target.value = '';
  if (!file) return;
  // No key file is that long, and nobody should have to wait for a film.
  const bytes = await file.slice(0, 100).arrayBuffer();
  order('useKey', { file: bytes }, [bytes]);
});

$('make-key').addEventListener('click', () => order('makeKey'));

$('forget-key').addEventListener('click', () => {
  order('forgetKey');
  showKey(null);
});

function showKey(address, problem) {
  $('forget-key').hidden = !address;
  $('make-key').hidden = Boolean(address);
  const text = $('key-text');
  text.className = problem ? 'problem' : '';
  if (address) text.replaceChildren('You pay from ', ...withLinks(address));
  else text.textContent = problem ? `This file is ${problem}` : 'There is no key to pay with.';
}

// The address isn't shown yet: nobody should send coins to a key that isn't really saved.
function saveKey(file) {
  const url = URL.createObjectURL(new Blob([file], { type: 'application/octet-stream' }));
  new Uint8Array(file).fill(0);
  const link = make('a');
  link.href = url;
  link.download = 'nimiq.key';
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
  $('key-text').className = '';
  $('key-text').textContent = 'The new key is in the file nimiq.key that your browser has just saved. Whoever has that file can '
    + 'spend what the key owns, and without it nobody can, so make a copy. Open it now to see its address.';
}
