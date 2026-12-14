// Card and hand-grid helpers.

/** Grid order: aces first. */
export const RANKS = 'AKQJT98765432';
export const SUITS = ['s', 'h', 'd', 'c'] as const;

export const SUIT_SYMBOL: Record<string, string> = { s: '♠', h: '♥', d: '♦', c: '♣' };
export const SUIT_COLOR: Record<string, string> = { s: '#cfd6e4', h: '#ff6b6b', d: '#5aa9ff', c: '#5fd38d' };

/** The hand class in the 13x13 grid: pairs on the diagonal, suited above. */
export function gridClass(row: number, col: number): string {
  const a = RANKS[row];
  const b = RANKS[col];
  if (row === col) return a + b;
  return row < col ? `${a}${b}s` : `${b}${a}o`;
}

/** The grid class of two cards: ["Ah", "Kd"] is "AKo". */
export function handClass(cards: string[]): string {
  const [a, b] = [...cards].sort((x, y) => RANKS.indexOf(x[0]) - RANKS.indexOf(y[0]));
  if (a[0] === b[0]) return a[0] + b[0];
  return `${a[0]}${b[0]}${a[1] === b[1] ? 's' : 'o'}`;
}

/** Number of card combinations in a class: 6 pairs, 4 suited, 12 offsuit. */
export function classCombos(cls: string): number {
  if (cls.length === 2) return 6;
  return cls.endsWith('s') ? 4 : 12;
}

/** Writes per-class weights back out as range text, e.g. "AA,AKs:0.5". */
export function rangeText(weights: Record<string, number>): string {
  const parts: string[] = [];
  for (let row = 0; row < 13; row++) {
    for (let col = 0; col < 13; col++) {
      const cls = gridClass(row, col);
      const w = weights[cls] ?? 0;
      if (w >= 0.995) parts.push(cls);
      else if (w > 0.005) parts.push(`${cls}:${w.toFixed(2)}`);
    }
  }
  return parts.join(',');
}

/** Formats chips without needless decimals: 10, 7.5, 3.33. */
export function chips(x: number): string {
  return String(Math.round(x * 100) / 100);
}

export function percent(x: number, digits = 1): string {
  return `${(x * 100).toFixed(digits)}%`;
}

/** Colours in the usual solver style: fold blue, check/call green, bets
 * from orange to red as they grow, all-in dark red. */
export function actionColors(actions: string[]): string[] {
  const aggressive = actions.filter((a) => a.startsWith('Bet') || a.startsWith('Raise'));
  return actions.map((a) => {
    if (a === 'Fold') return '#4a8fe0';
    if (a === 'Check' || a === 'Call') return '#3fae6a';
    if (a.startsWith('All-in')) return '#8e1b3a';
    const k = aggressive.indexOf(a);
    const t = aggressive.length > 1 ? k / (aggressive.length - 1) : 0.5;
    const mix = (x: number, y: number) => Math.round(x + (y - x) * t);
    return `rgb(${mix(242, 214)}, ${mix(170, 60)}, ${mix(90, 60)})`;
  });
}

const STREETS = ['Flop', 'Turn', 'River'];

/**
 * The street a line started on, from the board so far and who took each step
 * of the line (null for a dealt card).
 */
export function startStreet(board: string[], actors: (number | null)[]): string {
  const dealt = actors.filter((a) => a === null).length;
  return STREETS[board.length - dealt - 3];
}

/** The street the dealt card at step `i` of the line opens: "Turn" or "River". */
export function dealtStreet(board: string[], actors: (number | null)[], i: number): string {
  const start = board.length - actors.filter((a) => a === null).length;
  const before = actors.slice(0, i).filter((a) => a === null).length;
  return STREETS[start + before - 2];
}
