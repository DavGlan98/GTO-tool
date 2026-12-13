// Runs the WebAssembly solver off the main thread, so the page stays
// responsive while it works. Solving happens in steps; between steps the
// worker reports progress and can receive other requests or a stop.
//
// A flop or turn spot is solved split up when the device has several cores:
// this worker's instance takes the first street, and helper workers
// (river.worker.ts) each take some of the cards of the first deal, with
// everything after them. Every pass, this worker sends the helpers both
// players' reach where that card is dealt, adds up the values they send
// back, and finishes the first street with them. When solving ends, it
// collects the helpers' strategies so it holds the whole solution.

import wasmUrl from './solver.wasm?url';
import {
  BEGIN_ITERATION,
  CHANCE_REACH,
  EXPORT_SUMS,
  type Exports,
  FINISH_PASS,
  IMPORT_SUMS,
  RIVER_PASS,
  callBinary,
  callText,
  instantiate,
  request,
} from './wasm';

const compiled: Promise<WebAssembly.Module> = fetch(wasmUrl)
  .then((r) => r.arrayBuffer())
  .then((bytes) => WebAssembly.compile(bytes));
const ready: Promise<Exports> = compiled.then(instantiate);

let stopRequested = false;

interface Progress {
  ok: true;
  iterations: number;
  exploitability: number;
  ev: [number, number];
}

/** One helper worker, with promise-based calls. */
class Helper {
  private worker = new Worker(new URL('./river.worker.ts', import.meta.url), { type: 'module' });
  private nextId = 0;
  private pending = new Map<number, { resolve: (m: any) => void; reject: (e: Error) => void }>();

  constructor() {
    this.worker.onmessage = (event) => {
      const msg = event.data;
      const waiter = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      if (msg.ok) waiter?.resolve(msg);
      else waiter?.reject(new Error(msg.error));
    };
    this.worker.onerror = (event) => {
      for (const waiter of this.pending.values()) waiter.reject(new Error(event.message || 'A solver helper failed'));
      this.pending.clear();
    };
  }

  private send(message: object, transfer: Transferable[] = []): Promise<any> {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.worker.postMessage({ ...message, id }, transfer);
    });
  }

  init(module: WebAssembly.Module): Promise<void> {
    return this.send({ type: 'init', module });
  }

  async text(text: string): Promise<any> {
    const reply = (await this.send({ type: 'text', text })).reply;
    if (!reply.ok) throw new Error(reply.error);
    return reply;
  }

  async binary(bytes: Uint8Array): Promise<Uint8Array> {
    return new Uint8Array((await this.send({ type: 'binary', bytes })).bytes);
  }

  terminate() {
    this.worker.terminate();
  }
}

self.onmessage = async (event: MessageEvent) => {
  const msg = event.data;
  if (msg.type === 'stop') {
    stopRequested = true;
    return;
  }
  const w = await ready;
  if (msg.type === 'request') {
    self.postMessage({ type: 'reply', id: msg.id, reply: callText(w, msg.text) });
    return;
  }
  if (msg.type === 'library') {
    let reply;
    try {
      reply = await loadLibrary(w, msg.url);
    } catch (e) {
      reply = { ok: false, error: (e as Error).message };
    }
    self.postMessage({ type: 'reply', id: msg.id, reply });
    return;
  }
  if (msg.type === 'solve') {
    stopRequested = false;
    let reply;
    try {
      reply = helperCount() >= 2 && boardSize(msg.start) <= 4 ? await solveSplit(w, msg) : await solveWhole(w, msg);
    } catch (e) {
      reply = { ok: false, error: (e as Error).message };
    }
    self.postMessage({ type: 'reply', id: msg.id, reply });
  }
};

/**
 * Loads a library file (see src/library.rs): the spot's parameters, a JSON
 * summary, then a LOAD_LIBRARY request to pass on as it is.
 */
async function loadLibrary(w: Exports, url: string): Promise<any> {
  const reply = await fetch(url);
  if (!reply.ok) throw new Error(`Could not load ${url}: ${reply.status}`);
  const bytes = new Uint8Array(await reply.arrayBuffer());
  const view = new DataView(bytes.buffer);
  if (new TextDecoder().decode(bytes.subarray(0, 4)) !== 'GTOL' || view.getUint32(4, true) !== 1) {
    throw new Error('Not a library file this version can read');
  }
  let at = 8;
  const text = () => {
    const n = view.getUint32(at, true);
    const s = new TextDecoder().decode(bytes.subarray(at + 4, at + 4 + n));
    at += 4 + n;
    return s;
  };
  const params = text();
  const summary = JSON.parse(text());
  const start = callText(w, `solve_start\n${params}\nrole=library`);
  if (!start.ok) return start;
  callBinary(w, [], bytes.slice(at));
  return { ok: true, summary };
}

/** Helpers to start: one per core, less one for this worker. */
function helperCount(): number {
  return Math.min(Math.max((navigator.hardwareConcurrency || 1) - 1, 0), 16);
}

function boardSize(start: string): number {
  const board = /^board=(.*)$/m.exec(start)?.[1] ?? '';
  return board.replace(/[^0-9a-z]/gi, '').length / 2;
}

/**
 * Measuring (exploitability and EVs) costs about one iteration. Measure only
 * once the solving since the last measurement took 4 times as long as a
 * measurement, so it stays near a fifth of the time.
 */
class Pacer {
  private measureCost = 0;
  private solvedSince = 0;

  solved(ms: number) {
    this.solvedSince += ms;
  }

  due(): boolean {
    return this.solvedSince >= Math.max(300, 4 * this.measureCost);
  }

  measured(ms: number) {
    this.measureCost = ms;
    this.solvedSince = 0;
  }
}

/** Solves in this worker alone. */
async function solveWhole(w: Exports, msg: any): Promise<any> {
  const start = callText(w, msg.start);
  if (!start.ok) return start;
  let progress: Progress = { ok: true, iterations: 0, exploitability: start.exploitability, ev: [0, 0] };
  const pacer = new Pacer();
  let chunk = 1;
  while (true) {
    const step = Math.max(1, Math.min(chunk, msg.maxIterations - progress.iterations));
    const last = progress.iterations + step >= msg.maxIterations;
    const started = performance.now();
    const reply = callText(w, `solve_step\niterations=${step}\nmeasure=no`);
    if (!reply.ok) return reply;
    const elapsed = Math.max(performance.now() - started, 1);
    pacer.solved(elapsed);
    progress.iterations = reply.iterations;
    // Aim for about 150ms per chunk: smooth progress, prompt stops.
    chunk = Math.max(1, Math.min(500, Math.round((step * 150) / elapsed)));
    if (last || stopRequested || pacer.due()) {
      const t = performance.now();
      const measured = callText(w, 'solve_step\niterations=0');
      if (!measured.ok) return measured;
      pacer.measured(performance.now() - t);
      progress = measured;
    }
    self.postMessage({ type: 'progress', reply: progress });
    if (stopRequested || progress.exploitability <= msg.target || last) break;
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  return progress;
}

/** Solves a flop or turn spot with helper workers taking the first deal's cards. */
async function solveSplit(w: Exports, msg: any): Promise<any> {
  const start = callText(w, `${msg.start}\nrole=turn`);
  if (!start.ok) return start;
  const cards: number = start.deal_cards;
  const count = Math.min(helperCount(), cards);
  // Deal the river cards out in turn, so each helper gets every suit.
  const shares = Array.from({ length: count }, (_, h) =>
    Array.from({ length: cards }, (_, k) => k).filter((k) => k % count === h),
  );
  const helpers = shares.map(() => new Helper());
  try {
    const module = await compiled;
    await Promise.all(
      helpers.map(async (helper, h) => {
        await helper.init(module);
        await helper.text(`${msg.start}\nrole=rivers\ncards=${shares[h].join(',')}`);
      }),
    );

    // One pass for one player: reach out, river values back, turn finished.
    const pass = async (iteration: number, player: number, kind: number): Promise<Uint8Array> => {
      const reach = callBinary(w, [CHANCE_REACH, player, kind]);
      const req = request([RIVER_PASS, iteration, player, kind], reach);
      const parts = await Promise.all(helpers.map((helper) => helper.binary(req)));
      const total = new Float32Array(parts[0].byteLength / 4);
      for (const part of parts) {
        const values = new Float32Array(part.buffer, part.byteOffset, part.byteLength / 4);
        for (let i = 0; i < total.length; i++) total[i] += values[i];
      }
      return callBinary(w, [FINISH_PASS, player, kind], new Uint8Array(total.buffer));
    };

    let iterations = 0;
    const measure = async (): Promise<Progress> => {
      const values = [];
      for (const player of [0, 1]) {
        const out = new DataView((await pass(iterations, player, 1)).slice().buffer);
        values.push({ ev: out.getFloat64(0, true), best: out.getFloat64(8, true) });
      }
      return {
        ok: true,
        iterations,
        exploitability: ((values[0].best + values[1].best) / 2 / start.pot) * 100,
        ev: [values[0].ev, values[1].ev],
      };
    };

    const pacer = new Pacer();
    let t = performance.now();
    let progress = await measure();
    pacer.measured(performance.now() - t);
    let lastPost = 0;
    while (true) {
      const last = iterations + 1 >= msg.maxIterations;
      t = performance.now();
      const it = callBinary(w, [BEGIN_ITERATION]);
      iterations = new DataView(it.slice().buffer).getUint32(0, true);
      for (const player of [0, 1]) await pass(iterations, player, 0);
      pacer.solved(performance.now() - t);
      progress.iterations = iterations;
      let measured = false;
      if (last || stopRequested || pacer.due()) {
        t = performance.now();
        progress = await measure();
        pacer.measured(performance.now() - t);
        measured = true;
      }
      if (measured || performance.now() - lastPost > 150) {
        self.postMessage({ type: 'progress', reply: progress });
        lastPost = performance.now();
      }
      if (stopRequested || progress.exploitability <= msg.target || last) break;
    }

    // Collect the helpers' strategies, so this instance holds them all.
    for (const [h, helper] of helpers.entries()) {
      const sums = await helper.binary(request([EXPORT_SUMS]));
      callBinary(w, [IMPORT_SUMS, shares[h].length, ...shares[h]], sums);
    }
    return { ...progress, helpers: count };
  } finally {
    for (const helper of helpers) helper.terminate();
  }
}
