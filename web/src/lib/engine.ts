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
  /** Expected chips for [OOP, IP], counted from the start of the spot. */
  ev: [number, number];
}

export interface ClassStrategy {
  class: string;
  combos: number;
  freqs: number[];
}

/** Who took each step of a line: OOP (0), IP (1), or null for a dealt card. */
export type Actor = 0 | 1 | null;

export interface NodeView {
  /** null when the hand is over or the river is to be dealt. */
  player: 0 | 1 | null;
  ended: 'fold' | 'showdown' | null;
  /** The board so far, with the river once dealt. */
  board: string[];
  actors: Actor[];
  /** The river cards that can come, when the river is to be dealt. */
  deal: string[];
  pot: number;
  to_call: number;
  actions: string[];
  overall: number[];
  classes: ClassStrategy[];
}

/** One solved spot in the library. */
export interface LibrarySpot {
  board: string;
  /** Path under the library folder. */
  file: string;
  bytes: number;
  summary: { iterations: number; exploitability: number; ev: [number, number] };
}

/** Spots that share everything but the board. */
export interface LibraryGroup {
  id: string;
  title: string;
  /** The solve_start parameters, less the board. */
  params: Record<string, string>;
  spots: LibrarySpot[];
}

const LIBRARY = `${import.meta.env.BASE_URL}library/`;

export type Grade = 'best' | 'correct' | 'inaccuracy' | 'mistake' | 'blunder';

/** Where a trainer hand stands: the hero's options, or the result. */
export interface TrainerState {
  /** Every step so far: actions, and the river card when it comes. */
  line: string[];
  actors: Actor[];
  board: string[];
  /** 'street' when a library hand reaches the turn, where its data ends. */
  ended: 'fold' | 'showdown' | 'street' | null;
  pot: number;
  to_call?: number;
  actions?: string[];
  outcome?: 'won' | 'lost' | 'split';
  /** Chips the hero gets back, counting the starting pot as no one's. */
  result?: number;
}

export interface Deal extends TrainerState {
  hero: 0 | 1;
  hero_hand: string;
  villain_hand: string;
}

/** How the hero's decision compares with the solution, for their hand. */
export interface Graded {
  actions: string[];
  chosen: number;
  freqs: number[];
  evs: number[];
  loss: number;
  loss_pct: number;
  grade: Grade;
  /** Share of this hand the solution brings to this spot. */
  reached: number;
  pot: number;
}

/** One exact hand at a decision, for hand review. */
export interface HandReport {
  player: 0 | 1;
  actions: string[];
  /** How often the solution takes each action with this hand. */
  freqs: number[];
  /** Each action's EV for this hand, counting the street's starting pot as no one's. */
  evs: number[];
  /** Share of this hand the solution brings here; near 0, the frequencies mean little. */
  reached: number;
  /** The hand's weight in its range when the street's solve starts: 0.001 for a hand kept in for review. */
  weight: number;
  pot: number;
  /** With an action: its index, what it gives up against the best one, and its grade. */
  chosen?: number;
  loss?: number;
  loss_pct?: number;
  grade?: Grade;
}

const seed = () => Math.floor(Math.random() * 2 ** 32);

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

  /** Deals a trainer hand. `hero` is 0 (OOP), 1 (IP) or 'any'. */
  async deal(hero: string): Promise<Deal> {
    return this.request('deal', { hero, seed: seed() });
  }

  /** Grades the hero's action, then plays on to their next decision. */
  async answer(deal: Deal, line: string[], action: string): Promise<TrainerState & { graded: Graded }> {
    return this.request('answer', {
      hero: deal.hero,
      hero_hand: deal.hero_hand,
      villain_hand: deal.villain_hand,
      line: line.join(','),
      action,
      seed: seed(),
    });
  }

  /**
   * How `hand` (e.g. "AhKd") does at the decision after `line`, and with
   * `action`, how that choice compares. The solve must keep the hand in its
   * player's range (keep_oop or keep_ip).
   */
  async review(line: string[], hand: string, action?: string): Promise<HandReport> {
    return (await this.request('review', { line: line.join(','), hand, action: action ?? '' })).review;
  }

  /** The library's spots, or none if this build has no library. */
  async libraryIndex(): Promise<LibraryGroup[]> {
    try {
      const reply = await fetch(`${LIBRARY}index.json`);
      if (!reply.ok) return [];
      return (await reply.json()).groups.filter((g: LibraryGroup) => g.spots.length > 0);
    } catch {
      return [];
    }
  }

  /** Loads a library spot in place of any solve. */
  async loadLibrary(spot: LibrarySpot): Promise<void> {
    const url = new URL(`${LIBRARY}${spot.file}`, location.href).href;
    const reply = await this.send({ type: 'library', url });
    if (!reply.ok) throw new Error(reply.error);
  }

  /** The spot after `line`, which ends with a dealt card, as solve_start parameters. */
  async subgame(line: string[], extra: Record<string, string> = {}): Promise<string> {
    return (await this.request('subgame', { line: line.join(','), ...extra })).params;
  }

  /**
   * Solves until the target exploitability, the iteration cap, or stop().
   * `params` is the spot, or solve_start parameter lines from `subgame`.
   */
  async solve(
    params: Record<string, string | number> | string,
    target: number,
    maxIterations: number,
    onProgress: (p: Progress) => void,
  ): Promise<Progress> {
    this.onProgress = onProgress;
    try {
      const reply = await this.send({ type: 'solve', start: typeof params === 'string' ? `solve_start\n${params}` : encode('solve_start', params), target, maxIterations });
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
