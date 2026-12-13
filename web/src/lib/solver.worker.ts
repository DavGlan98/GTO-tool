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
    let iterations = 0;
    let chunk = 5;
    while (reply.ok) {
      const started = performance.now();
      const step = Math.max(1, Math.min(chunk, msg.maxIterations - iterations));
      reply = call(w, `solve_step\niterations=${step}`);
      if (!reply.ok) break;
      iterations = reply.iterations;
      // Aim for about 150ms per chunk: smooth progress, little overhead.
      const elapsed = Math.max(performance.now() - started, 1);
      chunk = Math.max(1, Math.min(500, Math.round((step * 150) / elapsed)));
      self.postMessage({ type: 'progress', reply });
      if (stopRequested || reply.exploitability <= msg.target || iterations >= msg.maxIterations) break;
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
    self.postMessage({ type: 'reply', id: msg.id, reply });
  }
};
