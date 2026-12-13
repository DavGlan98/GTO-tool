// Calling the WebAssembly solver: text requests with JSON replies, and the
// binary requests that split solving uses (see `handle_binary` in api.rs).

export interface Exports {
  memory: WebAssembly.Memory;
  alloc(len: number): number;
  call(ptr: number, len: number): number;
  call_binary(ptr: number, len: number): number;
  output_len(): number;
}

export async function instantiate(module: WebAssembly.Module): Promise<Exports> {
  const instance = await WebAssembly.instantiate(module);
  return instance.exports as unknown as Exports;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function send(w: Exports, bytes: Uint8Array, binary: boolean): Uint8Array {
  const ptr = w.alloc(bytes.length);
  new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
  const out = binary ? w.call_binary(ptr, bytes.length) : w.call(ptr, bytes.length);
  // Copy out: the next call may move or grow the memory.
  return new Uint8Array(w.memory.buffer, out, w.output_len()).slice();
}

export function callText(w: Exports, text: string): any {
  return JSON.parse(decoder.decode(send(w, encoder.encode(text), false)));
}

/** Sends u32 words then raw bytes; returns the reply's bytes, or throws. */
export function callBinary(w: Exports, words: number[], payload?: Uint8Array): Uint8Array {
  const out = send(w, request(words, payload), true);
  if (out[0] !== 0) throw new Error(decoder.decode(out.subarray(1)));
  return out.subarray(1);
}

export function request(words: number[], payload?: Uint8Array): Uint8Array {
  const bytes = new Uint8Array(4 * words.length + (payload?.length ?? 0));
  const view = new DataView(bytes.buffer);
  words.forEach((word, i) => view.setUint32(4 * i, word, true));
  if (payload) bytes.set(payload, 4 * words.length);
  return bytes;
}

// Binary operations, as in api.rs.
export const BEGIN_ITERATION = 1;
export const CHANCE_REACH = 2;
export const RIVER_PASS = 3;
export const FINISH_PASS = 4;
export const EXPORT_SUMS = 5;
export const IMPORT_SUMS = 6;
