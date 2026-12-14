// Hand review: a hand as it was played, and what the solver needs to study
// it. Plain logic with no imports, so `tests/review.test.ts` runs it in Node.
//
// Amounts are in big blinds. On each street a player's `put` is what they
// have put in on that street; a bet or raise is given by its total for the
// street ("raise to 12"), as hand histories write it.

export const SEATS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'] as const;
export type Seat = (typeof SEATS)[number];

/** After the flop the blinds act first. */
const POSTFLOP_ORDER: readonly Seat[] = ['SB', 'BB', 'UTG', 'HJ', 'CO', 'BTN'];
const BLIND: Partial<Record<Seat, number>> = { SB: 0.5, BB: 1 };

export interface Preflop {
  hero: Seat;
  villain: Seat;
  /** 'srp': one raise and a call. '3bp': a raise, a 3-bet and a call. */
  kind: 'srp' | '3bp';
  /** What the open raised to. */
  open: number;
  /** What the 3-bet raised to. */
  threeBet: number;
  /** The effective stack before the hand. */
  stack: number;
}

/** The two players' preflop roles and where the flop starts. */
export interface Matchup {
  /** The first raiser: whichever of the two acts first preflop. */
  opener: Seat;
  /** The caller in a single-raised pot, the 3-bettor in a 3-bet pot. */
  other: Seat;
  /** The seats out of position (player 0) and in position (player 1). */
  seats: [Seat, Seat];
  /** Preset ranges, as `@id`, for [OOP, IP]. */
  ranges: [string, string];
  /** 0 when the hero is out of position, 1 when in position. */
  hero: 0 | 1;
  pot: number;
  stack: number;
}

/** The matchup for a preflop, or an error to show. `presets` are the ids there are ranges for. */
export function matchup(p: Preflop, presets: ReadonlySet<string>): Matchup | string {
  if (p.hero === p.villain) return 'Pick two different seats.';
  const [opener, other] = SEATS.indexOf(p.hero) < SEATS.indexOf(p.villain) ? [p.hero, p.villain] : [p.villain, p.hero];
  if (opener === 'BB') return 'The big blind cannot open.';
  if (!(p.open > 1)) return 'The open must be more than 1bb.';
  if (p.kind === '3bp' && !(p.threeBet > p.open)) return 'The 3-bet must be more than the open.';
  const final = p.kind === 'srp' ? p.open : p.threeBet;
  if (!(p.stack > final)) return 'The stack must be more than the preflop raise.';

  const id = (s: Seat) => s.toLowerCase();
  const ranges: Record<string, string> =
    p.kind === 'srp'
      ? { [opener]: `${id(opener)}-rfi`, [other]: `${id(other)}-call-vs-${id(opener)}` }
      : { [opener]: `${id(opener)}-call-vs-${id(other)}-3bet`, [other]: `${id(other)}-3bet-vs-${id(opener)}` };
  for (const seat of [opener, other]) {
    if (!presets.has(ranges[seat])) return `There are no preset ranges for ${describe(p.kind, opener, other)} yet.`;
  }
  const seats: [Seat, Seat] =
    POSTFLOP_ORDER.indexOf(opener) < POSTFLOP_ORDER.indexOf(other) ? [opener, other] : [other, opener];
  const dead = SEATS.filter((s) => s !== opener && s !== other).reduce((sum, s) => sum + (BLIND[s] ?? 0), 0);
  return {
    opener,
    other,
    seats,
    ranges: [`@${ranges[seats[0]]}`, `@${ranges[seats[1]]}`],
    hero: seats[0] === p.hero ? 0 : 1,
    pot: 2 * final + dead,
    stack: p.stack - final,
  };
}

/**
 * Usual preflop sizes for two seats, as the preset ranges assume them: opens
 * of 2.5bb (3bb from the SB), 3-bets to 3 times the open in position and 4
 * times out of position.
 */
export function defaultSizes(a: Seat, b: Seat): { open: number; threeBet: number } {
  const [opener, other] = SEATS.indexOf(a) < SEATS.indexOf(b) ? [a, b] : [b, a];
  const open = opener === 'SB' ? 3 : 2.5;
  const inPosition = POSTFLOP_ORDER.indexOf(other) > POSTFLOP_ORDER.indexOf(opener);
  return { open, threeBet: open * (inPosition ? 3 : 4) };
}

export function describe(kind: 'srp' | '3bp', opener: Seat, other: Seat): string {
  return kind === 'srp' ? `${opener} opens and ${other} calls` : `${opener} opens, ${other} 3-bets and ${opener} calls`;
}

// --- Cards ---------------------------------------------------------------

const RANK_CHARS = '23456789TJQKA';

/** Reads cards written like "Ah Kd", "ahkd" or "10h": an error message if they do not parse. */
export function parseCards(text: string): string[] | string {
  const compact = text.replace(/10/g, 'T').replace(/[\s,]+/g, '');
  if (compact.length % 2 !== 0) return `Cannot read the cards "${text}".`;
  const cards: string[] = [];
  for (let i = 0; i < compact.length; i += 2) {
    const card = compact[i].toUpperCase() + compact[i + 1].toLowerCase();
    if (!RANK_CHARS.includes(card[0]) || !'shdc'.includes(card[1])) return `"${compact.slice(i, i + 2)}" is not a card.`;
    if (cards.includes(card)) return `${card} is there twice.`;
    cards.push(card);
  }
  return cards;
}

// --- Betting -------------------------------------------------------------

/** One action. A bet and a raise are both `bet`, with the street total they go to. */
export type Move = { type: 'check' } | { type: 'call' } | { type: 'fold' } | { type: 'bet'; to: number };

/** Where a street's betting stands. */
export interface StreetState {
  /** Who acts next: 0 (OOP) or 1 (IP), or null once the street is over. */
  toAct: 0 | 1 | null;
  /** What each player has put in on this street. */
  put: [number, number];
  /** The pot when the street began. */
  pot: number;
  /** What each player had behind when the street began. */
  behind: number;
  /** How the street ended: a fold, or both players in for the same. */
  ended: 'fold' | 'closed' | null;
  /** Bets and raises so far. */
  raises: number;
}

export function startStreet(pot: number, behind: number): StreetState {
  return { toAct: 0, put: [0, 0], pot, behind, ended: null, raises: 0 };
}

/** What the player to act may do. */
export interface Options {
  check: boolean;
  /** What calling puts in, in all, on this street; null if there is nothing to call. */
  call: number | null;
  fold: boolean;
  /** The smallest and largest a bet or raise may go to; null if none is allowed. */
  bet: { min: number; max: number } | null;
}

export function options(s: StreetState): Options | null {
  if (s.toAct === null) return null;
  const me = s.toAct;
  const facing = s.put[1 - me] > s.put[me];
  const opponentAllIn = s.put[1 - me] >= s.behind - 1e-9;
  // A raise must at least match the last raise; a bet at least 1bb.
  const last = Math.abs(s.put[1 - me] - s.put[me]);
  const min = Math.min(s.behind, facing ? s.put[1 - me] + Math.max(last, 1) : 1);
  return {
    check: !facing,
    call: facing ? s.put[1 - me] : null,
    fold: facing,
    bet: opponentAllIn || s.behind <= s.put[1 - me] ? null : { min, max: s.behind },
  };
}

/** The street after `move`, or an error message if the move is not allowed. */
export function play(s: StreetState, move: Move): StreetState | string {
  const o = options(s);
  if (!o || s.toAct === null) return 'The betting on this street is over.';
  const me = s.toAct;
  const put: [number, number] = [s.put[0], s.put[1]];
  const next = (toAct: 0 | 1 | null, ended: StreetState['ended'], raises = s.raises): StreetState => ({
    ...s,
    put,
    toAct,
    ended,
    raises,
  });
  switch (move.type) {
    case 'check':
      if (!o.check) return 'There is a bet to call: check is not possible.';
      // IP can only check after OOP did, which ends the street.
      return me === 1 ? next(null, 'closed') : next(1, null);
    case 'call':
      if (o.call === null) return 'There is nothing to call.';
      put[me] = o.call;
      return next(null, 'closed');
    case 'fold':
      if (!o.fold) return 'There is nothing to fold to: check instead.';
      return next(null, 'fold');
    case 'bet': {
      if (!o.bet) return 'No bet or raise is possible here.';
      const to = move.to;
      if (!(to > s.put[1 - me])) return `A ${o.call === null ? 'bet' : 'raise'} must be more than ${round(s.put[1 - me])}.`;
      if (to > o.bet.max + 1e-9) return `That is more than the ${round(o.bet.max)} left.`;
      put[me] = Math.min(to, s.behind);
      return next((1 - me) as 0 | 1, null, s.raises + 1);
    }
  }
}

/** Whether both players are all-in once this street's betting is over. */
export function allIn(s: StreetState): boolean {
  return s.ended === 'closed' && s.put[0] >= s.behind - 1e-9;
}

/** The pot and what each player has behind once the street is over. */
export function afterStreet(s: StreetState): { pot: number; behind: number } {
  return { pot: s.pot + s.put[0] + s.put[1], behind: s.behind - Math.max(s.put[0], s.put[1]) };
}

const round = (x: number) => Math.round(x * 100) / 100;

// --- A whole hand --------------------------------------------------------

export interface Street {
  /** The cards this street brings: three for the flop, one for the turn or river. */
  cards: string[];
  moves: Move[];
}

/** The hand as played, from the flop on. */
export interface Hand {
  preflop: Preflop;
  heroCards: string[];
  streets: Street[];
}

/** One street of a hand replayed: its state before and after each move. */
export interface PlayedStreet {
  name: 'Flop' | 'Turn' | 'River';
  /** The whole board on this street. */
  board: string[];
  moves: Move[];
  /** The state before each move, then after the last. */
  states: StreetState[];
}

const STREET_NAMES = ['Flop', 'Turn', 'River'] as const;

/**
 * Replays a hand's streets from the flop: each street's states, as far as
 * the moves go. An error message if a move is not allowed or the cards are
 * wrong. A street with no cards yet ends the replay.
 */
export function replay(m: Matchup, hand: Hand): PlayedStreet[] | string {
  const seen = new Set(hand.heroCards);
  let { pot, stack: behind } = m;
  const played: PlayedStreet[] = [];
  const board: string[] = [];
  for (const [i, street] of hand.streets.entries()) {
    if (i >= 3) break;
    if (street.cards.length === 0) break;
    const name = STREET_NAMES[i];
    if (street.cards.length !== (i === 0 ? 3 : 1)) return `The ${name.toLowerCase()} needs ${i === 0 ? 'three cards' : 'one card'}.`;
    for (const c of street.cards) {
      if (seen.has(c)) return `${c} is dealt twice.`;
      seen.add(c);
    }
    board.push(...street.cards);
    if (i > 0) {
      const before = played[i - 1].states.at(-1)!;
      if (before.ended !== 'closed') return `The ${STREET_NAMES[i - 1].toLowerCase()} betting is not finished.`;
    }
    let state = startStreet(pot, behind);
    const states = [state];
    // All-in before this street: the cards come, with no more betting.
    if (i > 0 && allIn(played[i - 1].states.at(-1)!)) state = { ...state, toAct: null, ended: 'closed' };
    states[0] = state;
    for (const move of street.moves) {
      const next = play(state, move);
      if (typeof next === 'string') return `${name}: ${next}`;
      state = next;
      states.push(state);
    }
    played.push({ name, board: [...board], moves: street.moves, states });
    if (state.ended === 'fold') break;
    ({ pot, behind } = afterStreet(state));
  }
  return played;
}

// --- Solving ---------------------------------------------------------------

/** Bet and raise sizes for one street, in percent of the pot as the solver reads them. */
export interface Sizes {
  bets: [number[], number[]];
  raises: [number[], number[]];
  allIn: boolean;
  /** Whether each player faced a bet or raise on the street (set by usedSizes). */
  faced?: [boolean, boolean];
}

/**
 * The sizes a street's moves used, as the solver measures them: a bet in
 * percent of the pot, a raise in percent of the pot after calling. All-in
 * moves are counted as all-in, not as a size.
 */
export function usedSizes(street: PlayedStreet): Sizes {
  const sizes: Sizes = { bets: [[], []], raises: [[], []], allIn: false, faced: [false, false] };
  street.moves.forEach((move, k) => {
    const s = street.states[k];
    if (s.toAct === null) return;
    const me = s.toAct;
    if (s.put[1 - me] > s.put[me]) sizes.faced![me] = true;
    if (move.type !== 'bet') return;
    if (move.to >= s.behind - 1e-9) {
      sizes.allIn = true;
      return;
    }
    const facing = s.put[1 - me];
    if (facing > s.put[me]) {
      sizes.raises[me].push(percent((move.to - facing) / (s.pot + 2 * facing)));
    } else {
      sizes.bets[me].push(percent(move.to / s.pot));
    }
  });
  return sizes;
}

const percent = (f: number) => Math.round(f * 100 * 1000) / 1000;

/**
 * The solver's sizes for a street: the standard ones with the hand's own
 * added. A player who raised gets only the raise sizes they used, since each
 * raise size multiplies the tree. With `lean`, a player who never faced a bet
 * in the hand gets no raises at all: none of their decisions in the hand
 * offers one, and dropping raises from lines the hand never took about halves
 * a flop solve.
 */
export function mergeSizes(
  standard: { bets: number[]; raises: number[]; allIn: boolean },
  used: Sizes | null,
  lean = false,
): Sizes {
  const merged: Sizes = {
    bets: [[...standard.bets], [...standard.bets]],
    raises: [[...standard.raises], [...standard.raises]],
    allIn: standard.allIn || (used?.allIn ?? false),
  };
  if (used) {
    for (const p of [0, 1] as const) {
      // A standard size next to one the hand used only splits the same play in two.
      const far = (x: number) => used.bets[p].every((u) => Math.abs(x - u) > 0.1 * u);
      merged.bets[p] = unique([...standard.bets.filter(far), ...used.bets[p]]);
      if (used.raises[p].length > 0) merged.raises[p] = unique(used.raises[p]);
      else if (lean && used.faced && !used.faced[p]) merged.raises[p] = [];
    }
  }
  return merged;
}

const unique = (xs: number[]) => [...new Set(xs)].sort((a, b) => a - b);

/** The solve_start keys for a street's sizes: prefix 'flop_', 'turn_' or '' for the river. */
export function sizeParams(prefix: string, s: Sizes): Record<string, string> {
  const list = (xs: number[]) => xs.join(',');
  return {
    [`${prefix}oop_bets`]: list(s.bets[0]),
    [`${prefix}ip_bets`]: list(s.bets[1]),
    [`${prefix}oop_raises`]: list(s.raises[0]),
    [`${prefix}ip_raises`]: list(s.raises[1]),
    [`${prefix}allin`]: s.allIn ? 'yes' : 'no',
  };
}

/**
 * The standard sizes of the solve for each street of a hand. A street is
 * solved with its later streets kept lean: they are solved again, with the
 * hand's own sizes, when the hand gets there.
 */
export const STANDARD: Record<'Flop' | 'Turn' | 'River', Record<'flop_' | 'turn_' | '', { bets: number[]; raises: number[]; allIn: boolean }>> = {
  Flop: {
    flop_: { bets: [33], raises: [100], allIn: false },
    turn_: { bets: [66], raises: [], allIn: false },
    '': { bets: [75], raises: [], allIn: false },
  },
  Turn: {
    flop_: { bets: [], raises: [], allIn: false },
    turn_: { bets: [66], raises: [100], allIn: false },
    '': { bets: [75], raises: [], allIn: true },
  },
  River: {
    flop_: { bets: [], raises: [], allIn: false },
    turn_: { bets: [], raises: [], allIn: false },
    '': { bets: [33, 75], raises: [100], allIn: true },
  },
};

/** The solve_start size keys for solving from street `k` of a replayed hand. */
export function solveSizes(played: PlayedStreet[], k: number): Record<string, string> {
  const name = played[k].name;
  const prefixes = (['flop_', 'turn_', ''] as const).slice(k);
  const params: Record<string, string> = {};
  prefixes.forEach((prefix, j) => {
    // Only the street being solved gets the hand's own sizes.
    const used = j === 0 ? usedSizes(played[k]) : null;
    // Raises are trimmed only where later streets make them expensive.
    Object.assign(params, sizeParams(prefix, mergeSizes(STANDARD[name][prefix], used, name !== 'River')));
  });
  // The tree allows this many bets and raises per street.
  const most = Math.max(3, ...played.map((s) => s.states.at(-1)!.raises));
  params.max_raises = String(most);
  return params;
}

/**
 * The solver's label for a move among `actions` (as `view` lists them): the
 * same word for a check, call or fold, and for a bet or raise the closest
 * amount, or all-in when the move put everything in.
 */
export function moveLabel(move: Move, state: StreetState, actions: string[]): string | null {
  if (move.type !== 'bet') {
    const word = move.type[0].toUpperCase() + move.type.slice(1);
    return actions.includes(word) ? word : null;
  }
  if (move.to >= state.behind - 1e-9) return actions.find((a) => a.startsWith('All-in')) ?? null;
  let best: string | null = null;
  let gap = Infinity;
  for (const a of actions) {
    const m = /^(?:Bet|Raise|All-in) ([\d.]+)$/.exec(a);
    if (!m) continue;
    const d = Math.abs(Number(m[1]) - move.to);
    if (d < gap) [best, gap] = [a, d];
  }
  return best;
}

/** A move in words, e.g. "bets 4.5" or "raises to 12". */
export function moveText(move: Move, state: StreetState): string {
  if (move.type !== 'bet') return { check: 'checks', call: 'calls', fold: 'folds' }[move.type];
  if (move.to >= state.behind - 1e-9) return `goes all-in for ${round(move.to)}`;
  const me = state.toAct ?? 0;
  return state.put[1 - me] > state.put[me] ? `raises to ${round(move.to)}` : `bets ${round(move.to)}`;
}
