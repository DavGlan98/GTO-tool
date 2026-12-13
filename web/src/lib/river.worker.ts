// A helper for split solving: one WebAssembly instance that solves the
// rivers after some of the river cards. The solver worker starts several of
// these and passes them reach and values every pass.

import { type Exports, callBinary, callText, instantiate } from './wasm';

let w: Exports | null = null;

self.onmessage = async (event: MessageEvent) => {
  const msg = event.data;
  try {
    if (msg.type === 'init') {
      w = await instantiate(msg.module);
      self.postMessage({ id: msg.id, ok: true });
    } else if (msg.type === 'text') {
      self.postMessage({ id: msg.id, ok: true, reply: callText(w!, msg.text) });
    } else if (msg.type === 'binary') {
      // The request arrives as u32 words already, so send it as the payload.
      const out = callBinary(w!, [], new Uint8Array(msg.bytes));
      const buffer = out.slice().buffer;
      self.postMessage({ id: msg.id, ok: true, bytes: buffer }, { transfer: [buffer] });
    }
  } catch (e) {
    self.postMessage({ id: msg.id, ok: false, error: (e as Error).message });
  }
};
