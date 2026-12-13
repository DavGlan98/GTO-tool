// The app's handle on the solver running in a worker.

export interface Preset {
  id: string;
  name: string;
  quality: string;
  source: string;
  notes: string;
  range: string;
}

export interface Progress {
  iterations: number;
  /** Percent of the pot a perfect opponent could win; 0 is exactly GTO. */
  exploitability: number;
  /** Expected chips for [OOP, IP], counted from the start of the river. */
  ev: [number, number];
}

export interface ClassStrategy {
  class: string;
  combos: number;
  freqs: number[];
}

export interface NodeView {
  player: 0 | 1 | null;
  ended: 'fold' | 'showdown' | null;
  pot: number;
  to_call: number;
  actions: string[];
  overall: number[];
  classes: ClassStrategy[];
}

type Reply = { ok: true; [key: string]: any } | { ok: false; error: string };

function encode(command: string, params: Record<string, string | number> = {}): string {
  const lines = Object.entries(params).map(([k, v]) => `${k}=${String(v).replace(/[\r\n]+/g, ' ')}`);
  return [command, ...lines].join('\n');
}

export class Engine {
  private worker = new Worker(new URL('./solver.worker.ts', import.meta.url), { type: 'module' });
  private nextId = 0;
  private pending = new Map<number, (reply: Reply) => void>();
  private onProgress: ((p: Progress) => void) | null = null;

  constructor() {
    this.worker.onmessage = (event) => {
      const msg = event.data;
      if (msg.type === 'progress') {
        this.onProgress?.(msg.reply);
      } else if (msg.type === 'reply') {
        this.pending.get(msg.id)?.(msg.reply);
        this.pending.delete(msg.id);
      }
    };
  }

  private send(message: object): Promise<Reply> {
    const id = this.nextId++;
    return new Promise((resolve) => {
      this.pending.set(id, resolve);
      this.worker.postMessage({ ...message, id });
    });
  }

  private async request(command: string, params: Record<string, string | number> = {}): Promise<any> {
    const reply = await this.send({ type: 'request', text: encode(command, params) });
    if (!reply.ok) throw new Error(reply.error);
    return reply;
  }

  async presets(): Promise<Preset[]> {
    return (await this.request('presets')).presets;
  }

  /** How much of each hand class the range holds (0 to 1), and its size. */
  async range(text: string): Promise<{ combos: number; classes: Record<string, number> }> {
    return this.request('range', { text });
  }

  async view(line: string[]): Promise<NodeView> {
    return this.request('view', { line: line.join(',') });
  }

  /** Solves until the target exploitability, the iteration cap, or stop(). */
  async solve(
    params: Record<string, string | number>,
    target: number,
    maxIterations: number,
    onProgress: (p: Progress) => void,
  ): Promise<Progress> {
    this.onProgress = onProgress;
    try {
      const reply = await this.send({ type: 'solve', start: encode('solve_start', params), target, maxIterations });
      if (!reply.ok) throw new Error(reply.error);
      return reply as unknown as Progress;
    } finally {
      this.onProgress = null;
    }
  }

  stop() {
    this.worker.postMessage({ type: 'stop' });
  }
}
