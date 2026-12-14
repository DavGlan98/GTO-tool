// Run with `npm test`: Node runs TypeScript directly.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type Hand,
  type Matchup,
  type Move,
  type Preflop,
  defaultSizes,
  matchup,
  moveLabel,
  moveText,
  parseCards,
  play,
  replay,
  solveSizes,
  startStreet,
  usedSizes,
} from '../src/lib/review.ts';

const PRESETS = new Set([
  'btn-rfi',
  'sb-rfi',
  'co-rfi',
  'bb-call-vs-btn',
  'bb-call-vs-sb',
  'sb-3bet-vs-btn',
  'btn-call-vs-sb-3bet',
]);

const preflop = (over: Partial<Preflop> = {}): Preflop => ({
  hero: 'BB',
  villain: 'BTN',
  kind: 'srp',
  open: 2.5,
  threeBet: 10,
  stack: 100,
  ...over,
});

const ok = (m: Matchup | string): Matchup => {
  if (typeof m === 'string') throw new Error(m);
  return m;
};

test('a single-raised pot: BTN opens, BB calls', () => {
  const m = ok(matchup(preflop(), PRESETS));
  assert.deepEqual(m.seats, ['BB', 'BTN']);
  assert.deepEqual(m.ranges, ['@bb-call-vs-btn', '@btn-rfi']);
  assert.equal(m.hero, 0);
  // 2.5 each and the SB's dead half blind.
  assert.equal(m.pot, 5.5);
  assert.equal(m.stack, 97.5);
});

test('blind versus blind: the SB is out of position', () => {
  const m = ok(matchup(preflop({ hero: 'SB', villain: 'BB', open: 3 }), PRESETS));
  assert.deepEqual(m.seats, ['SB', 'BB']);
  assert.deepEqual(m.ranges, ['@sb-rfi', '@bb-call-vs-sb']);
  assert.equal(m.pot, 6);
});

test('a 3-bet pot: the later seat 3-bets', () => {
  const m = ok(matchup(preflop({ hero: 'BTN', villain: 'SB', kind: '3bp' }), PRESETS));
  assert.equal(m.opener, 'BTN');
  assert.deepEqual(m.ranges, ['@sb-3bet-vs-btn', '@btn-call-vs-sb-3bet']);
  assert.equal(m.hero, 1);
  // 10 each and the BB's dead blind.
  assert.equal(m.pot, 21);
  assert.equal(m.stack, 90);
});

test('matchups without presets or with bad sizes are refused', () => {
  assert.match(matchup(preflop({ hero: 'UTG', villain: 'HJ' }), PRESETS) as string, /no preset ranges/);
  assert.match(matchup(preflop({ hero: 'BB', villain: 'BB' }), PRESETS) as string, /two different/);
  assert.match(matchup(preflop({ kind: '3bp', threeBet: 2 }), PRESETS) as string, /more than the open/);
});

test('default sizes follow the presets', () => {
  assert.deepEqual(defaultSizes('BTN', 'CO'), { open: 2.5, threeBet: 7.5 });
  assert.deepEqual(defaultSizes('BTN', 'SB'), { open: 2.5, threeBet: 10 });
  assert.deepEqual(defaultSizes('SB', 'BB'), { open: 3, threeBet: 9 });
});

test('cards parse in the usual spellings', () => {
  assert.deepEqual(parseCards('Ah Kd'), ['Ah', 'Kd']);
  assert.deepEqual(parseCards('ahkd'), ['Ah', 'Kd']);
  assert.deepEqual(parseCards('10s, 9c'), ['Ts', '9c']);
  assert.match(parseCards('Ah Ah') as string, /twice/);
  assert.match(parseCards('Ax') as string, /not a card/);
});

test('betting: check, bet, raise, call', () => {
  let s = startStreet(6, 97);
  const step = (move: Move) => {
    const next = play(s, move);
    if (typeof next === 'string') throw new Error(next);
    s = next;
  };
  step({ type: 'check' });
  assert.equal(s.toAct, 1);
  step({ type: 'bet', to: 4 });
  assert.equal(s.toAct, 0);
  assert.match(play(s, { type: 'check' }) as string, /check is not possible/);
  step({ type: 'bet', to: 14 });
  step({ type: 'call' });
  assert.equal(s.ended, 'closed');
  assert.deepEqual(s.put, [14, 14]);
});

test('betting: a check behind ends the street, and a fold ends the hand', () => {
  const after = (moves: Move[]) => moves.reduce((s, m) => play(s as never, m) as never, startStreet(6, 97) as unknown);
  assert.equal((after([{ type: 'check' }, { type: 'check' }]) as { ended: string }).ended, 'closed');
  assert.equal((after([{ type: 'bet', to: 3 }, { type: 'fold' }]) as { ended: string }).ended, 'fold');
  assert.match(play(startStreet(6, 97), { type: 'bet', to: 200 }) as string, /more than the 97 left/);
});

const BTN_BB = ok(matchup(preflop(), PRESETS));

const hand = (streets: Hand['streets']): Hand => ({ preflop: preflop(), heroCards: ['Ah', 'Kd'], streets });

test('replay follows the pot and stacks from street to street', () => {
  const played = replay(
    BTN_BB,
    hand([
      { cards: ['Qs', '8d', '4c'], moves: [{ type: 'check' }, { type: 'bet', to: 2 }, { type: 'call' }] },
      { cards: ['2h'], moves: [{ type: 'check' }, { type: 'check' }] },
      { cards: ['7s'], moves: [{ type: 'bet', to: 6 }] },
    ]),
  );
  if (typeof played === 'string') throw new Error(played);
  assert.equal(played.length, 3);
  assert.deepEqual(played[2].board, ['Qs', '8d', '4c', '2h', '7s']);
  // 5.5 + 2 + 2.
  assert.equal(played[1].states[0].pot, 9.5);
  assert.equal(played[2].states[0].behind, 95.5);
  // The river is still going: IP is to act.
  assert.equal(played[2].states.at(-1)!.toAct, 1);
});

test('replay refuses repeated cards and streets dealt too early', () => {
  assert.match(replay(BTN_BB, hand([{ cards: ['Ah', '8d', '4c'], moves: [] }])) as string, /dealt twice/);
  assert.match(
    replay(BTN_BB, hand([{ cards: ['Qs', '8d', '4c'], moves: [{ type: 'check' }] }, { cards: ['2h'], moves: [] }])) as string,
    /not finished/,
  );
});

test('sizes come out as the solver measures them', () => {
  const played = replay(
    BTN_BB,
    hand([{ cards: ['Qs', '8d', '4c'], moves: [{ type: 'check' }, { type: 'bet', to: 2.75 }, { type: 'bet', to: 11 }, { type: 'call' }] }]),
  );
  if (typeof played === 'string') throw new Error(played);
  const used = usedSizes(played[0]);
  // IP bets half the 5.5 pot; OOP raises 8.25 more into 5.5 + 2 * 2.75 = 11.
  assert.deepEqual(used.bets, [[], [50]]);
  assert.deepEqual(used.raises, [[75], []]);
  const params = solveSizes(played, 0);
  assert.equal(params.flop_ip_bets, '33,50');
  assert.equal(params.flop_oop_raises, '75');
  assert.equal(params.flop_ip_raises, '100');
  assert.equal(params.turn_oop_bets, '66');
  assert.equal(params.allin, 'no');
});

test('only a player who faced a bet gets raises before the river', () => {
  const called = replay(BTN_BB, hand([{ cards: ['Qs', '8d', '4c'], moves: [{ type: 'check' }, { type: 'bet', to: 2 }, { type: 'call' }] }]));
  if (typeof called === 'string') throw new Error(called);
  assert.equal(solveSizes(called, 0).flop_oop_raises, '100');
  assert.equal(solveSizes(called, 0).flop_ip_raises, '');
  const checked = replay(BTN_BB, hand([{ cards: ['Qs', '8d', '4c'], moves: [{ type: 'check' }, { type: 'check' }] }]));
  if (typeof checked === 'string') throw new Error(checked);
  assert.equal(solveSizes(checked, 0).flop_oop_raises, '');
  assert.equal(solveSizes(checked, 0).flop_ip_raises, '');
});

test('a standard size close to a used one gives way to it', () => {
  const played = replay(BTN_BB, hand([{ cards: ['Qs', '8d', '4c'], moves: [{ type: 'check' }, { type: 'bet', to: 2 }] }]));
  if (typeof played === 'string') throw new Error(played);
  // 2 into 5.5 is 36.4%, within a tenth of the standard 33%.
  assert.equal(solveSizes(played, 0).flop_ip_bets, '36.364');
  assert.equal(solveSizes(played, 0).flop_oop_bets, '33');
});

test('moves map to the closest action the solver has', () => {
  const s = startStreet(6, 97);
  const actions = ['Check', 'Bet 1.98', 'Bet 4.5', 'All-in 97'];
  assert.equal(moveLabel({ type: 'bet', to: 4.5 }, s, actions), 'Bet 4.5');
  assert.equal(moveLabel({ type: 'bet', to: 2 }, s, actions), 'Bet 1.98');
  assert.equal(moveLabel({ type: 'bet', to: 97 }, s, actions), 'All-in 97');
  assert.equal(moveLabel({ type: 'check' }, s, actions), 'Check');
  assert.equal(moveLabel({ type: 'fold' }, s, actions), null);
  assert.equal(moveText({ type: 'bet', to: 4.5 }, s), 'bets 4.5');
});
