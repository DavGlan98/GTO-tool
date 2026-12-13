// Runs the WebAssembly solver off the main thread, so the page stays
// responsive while it works. Solving happens in chunks; between chunks the
// worker reports progress and can receive other requests or a stop.

import wasmUrl from './solver.wasm?url';

interface Exports {
  memory: WebAssembly.Memory;
  alloc(len: number): number;
  call(ptr: number, len: number): number;
  output_len(): number;
}

const ready: Promise<Exports> = fetch(wasmUrl)
  .then((r) => r.arrayBuffer())
  .then((bytes) => WebAssembly.instantiate(bytes))
  .then((r) => r.instance.exports as unknown as Exports);

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function call(w: Exports, text: string): any {
  const bytes = encoder.encode(text);
  const ptr = w.alloc(bytes.length);
  new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
  const out = w.call(ptr, bytes.length);
  return JSON.parse(decoder.decode(new Uint8Array(w.memory.buffer, out, w.output_len())));
}

let stopRequested = false;

self.onmessage = async (event: MessageEvent) => {
  const msg = event.data;
  if (msg.type === 'stop') {
    stopRequested = true;
    return;
  }
  const w = await ready;
  if (msg.type === 'request') {
    self.postMessage({ type: 'reply', id: msg.id, reply: call(w, msg.text) });
    return;
  }
  if (msg.type === 'solve') {
    stopRequested = false;
    let reply = call(w, msg.start);
    if (!reply.ok) {
      self.postMessage({ type: 'reply', id: msg.id, reply });
      return;
    }
    // The latest measurement; iterations move on between measurements.
    let progress = { ok: true, iterations: 0, exploitability: reply.exploitability, ev: [0, 0] };
    let chunk = 1;
    // Measuring (exploitability and EVs) costs about one iteration. Do it
    // only once the solving since the last measurement took 4 times as
    // long as a measurement, so it stays near a fifth of the time.
    let measureCost = 0;
    let solvedSince = 0;
    while (true) {
      const step = Math.max(1, Math.min(chunk, msg.maxIterations - progress.iterations));
      const last = progress.iterations + step >= msg.maxIterations;
      const started = performance.now();
      reply = call(w, `solve_step\niterations=${step}\nmeasure=no`);
      if (!reply.ok) break;
      const elapsed = Math.max(performance.now() - started, 1);
      solvedSince += elapsed;
      progress.iterations = reply.iterations;
      // Aim for about 150ms per chunk: smooth progress, prompt stops.
      chunk = Math.max(1, Math.min(500, Math.round((step * 150) / elapsed)));
      if (last || stopRequested || solvedSince >= Math.max(300, 4 * measureCost)) {
        const t = performance.now();
        reply = call(w, 'solve_step\niterations=0');
        if (!reply.ok) break;
        measureCost = performance.now() - t;
        solvedSince = 0;
        progress = { ...reply };
      }
      self.postMessage({ type: 'progress', reply: progress });
      if (stopRequested || progress.exploitability <= msg.target || last) break;
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
    self.postMessage({ type: 'reply', id: msg.id, reply: reply.ok ? progress : reply });
  }
};
