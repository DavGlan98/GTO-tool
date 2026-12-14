<script lang="ts">
  // Entering a hand as it was played: seats and preflop action, the hero's
  // cards, then each street's cards and actions, in big blinds.
  import type { Preset } from './engine';
  import { SUIT_COLOR, SUIT_SYMBOL, chips } from './cards';
  import {
    type Hand,
    type Matchup,
    type Move,
    type PlayedStreet,
    type Preflop,
    SEATS,
    type Seat,
    allIn,
    defaultSizes,
    describe,
    matchup,
    moveText,
    options,
    parseCards,
    play,
    replay,
  } from './review';

  let {
    presets,
    busy = false,
    onreview,
  }: {
    presets: Preset[];
    /** While a review is solving: entry stays open, but a new review waits. */
    busy?: boolean;
    onreview: (m: Matchup, hand: Hand, played: PlayedStreet[]) => void;
  } = $props();

  let preflop: Preflop = $state({ hero: 'BB', villain: 'BTN', kind: 'srp', open: 2.5, threeBet: 10, stack: 100 });
  let heroText = $state('');
  let cardText = $state(['', '', '']);
  let moves: Move[][] = $state([[], [], []]);
  let amount: number | null = $state(null);
  let moveError = $state('');

  const presetIds = $derived(new Set(presets.map((p) => p.id)));
  const presetName = (range: string) => presets.find((p) => `@${p.id}` === range)?.name ?? range;
  const m = $derived(matchup(preflop, presetIds));

  /** The hand so far, or what is wrong with it. */
  const entered = $derived.by((): { hand: Hand; played: PlayedStreet[] } | string => {
    if (typeof m === 'string') return m;
    const heroCards = parseCards(heroText);
    if (typeof heroCards === 'string') return `Your cards: ${heroCards}`;
    if (heroCards.length !== 2) return 'Enter your two cards.';
    const streets = [];
    for (const [i, text] of cardText.entries()) {
      const cards = text.trim() ? parseCards(text) : [];
      if (typeof cards === 'string') return `${['Flop', 'Turn', 'River'][i]}: ${cards}`;
      streets.push({ cards, moves: moves[i] });
    }
    const hand: Hand = { preflop, heroCards, streets };
    const played = replay(m, hand);
    return typeof played === 'string' ? played : { hand, played };
  });

  /** The street whose betting is being entered, and where it stands. */
  const active = $derived.by(() => {
    if (typeof entered === 'string' || entered.played.length === 0) return null;
    const k = entered.played.length - 1;
    const state = entered.played[k].states.at(-1)!;
    return { k, state, street: entered.played[k] };
  });

  /** Whether the next street's card is wanted: the betting before it is over. */
  function wantsCard(i: number): boolean {
    if (i === 0) return true;
    if (typeof entered === 'string') return cardText[i].trim() !== '';
    const before = entered.played[i - 1];
    return before !== undefined && before.states.at(-1)!.ended === 'closed';
  }

  const handOver = $derived(
    active !== null &&
      (active.state.ended === 'fold' || (active.k === 2 && active.state.ended === 'closed')),
  );

  function seatName(p: 0 | 1): string {
    if (typeof m === 'string') return '';
    return `${m.seats[p]}${p === m.hero ? ' (you)' : ''}`;
  }

  function setSeat(which: 'hero' | 'villain', seat: Seat) {
    preflop[which] = seat;
    Object.assign(preflop, defaultSizes(preflop.hero, preflop.villain));
  }

  function add(move: Move) {
    if (!active) return;
    const next = play(active.state, move);
    if (typeof next === 'string') {
      moveError = next;
      return;
    }
    moveError = '';
    moves[active.k] = [...moves[active.k], move];
    amount = null;
  }

  function undo() {
    moveError = '';
    for (let k = 2; k >= 0; k--) {
      if (moves[k].length > 0) {
        moves[k] = moves[k].slice(0, -1);
        return;
      }
    }
  }

  /** Bet sizes as fractions of the pot, or raise sizes as multiples of the bet faced. */
  function quickSizes(): { label: string; to: number }[] {
    if (!active || active.state.toAct === null) return [];
    const s = active.state;
    const me = s.toAct!;
    const facing = s.put[1 - me];
    const potNow = s.pot + s.put[0] + s.put[1];
    const sizes =
      facing > s.put[me]
        ? [2.5, 3, 4].map((x) => ({ label: `${x}x`, to: facing * x }))
        : [1 / 3, 1 / 2, 2 / 3, 1].map((f) => ({ label: f === 1 ? 'pot' : `${Math.round(f * 100)}%`, to: f * potNow }));
    return sizes.filter((q) => q.to < s.behind).map((q) => ({ ...q, to: Math.round(q.to * 100) / 100 }));
  }

  function review() {
    if (typeof m === 'string' || typeof entered === 'string') return;
    onreview(m, entered.hand, entered.played);
  }

  const card = (c: string) => ({ text: `${c[0]}${SUIT_SYMBOL[c[1]]}`, color: SUIT_COLOR[c[1]] });
</script>

<div class="panel">
  <h3>Seats</h3>
  <div class="fields">
    <label
      >You
      <select value={preflop.hero} onchange={(e) => setSeat('hero', e.currentTarget.value as Seat)}>
        {#each SEATS as s}<option>{s}</option>{/each}
      </select>
    </label>
    <label
      >Villain
      <select value={preflop.villain} onchange={(e) => setSeat('villain', e.currentTarget.value as Seat)}>
        {#each SEATS as s}<option>{s}</option>{/each}
      </select>
    </label>
    <label
      >Pot
      <select bind:value={preflop.kind}>
        <option value="srp">Single-raised</option>
        <option value="3bp">3-bet</option>
      </select>
    </label>
  </div>
  <div class="fields">
    <label>Open to <input type="number" min="1" step="0.5" bind:value={preflop.open} /></label>
    {#if preflop.kind === '3bp'}
      <label>3-bet to <input type="number" min="2" step="0.5" bind:value={preflop.threeBet} /></label>
    {/if}
    <label>Stacks <input type="number" min="10" step="5" bind:value={preflop.stack} /></label>
  </div>
  {#if typeof m === 'string'}
    <p class="error small">{m}</p>
  {:else}
    <p class="muted small">
      {describe(preflop.kind, m.opener, m.other)}: pot {chips(m.pot)}, {chips(m.stack)} behind. Ranges: {presetName(
        m.ranges[0],
      )} vs {presetName(m.ranges[1])}.
    </p>
  {/if}
  <p class="muted small">All amounts in big blinds. Stacks are the smaller of the two, before the hand.</p>
</div>

<div class="panel">
  <h3>Your cards</h3>
  <input class="cards" placeholder="e.g. Ah Kd" bind:value={heroText} />
</div>

{#if typeof m !== 'string'}
  <div class="panel">
    <h3>The hand</h3>
    {#each ['Flop', 'Turn', 'River'] as name, i}
      {#if wantsCard(i)}
        <div class="street">
          <label class="street-cards"
            >{name}
            <input class="cards" placeholder={i === 0 ? 'e.g. Qs 8d 4c' : 'e.g. 2h'} bind:value={cardText[i]} />
          </label>
          {#if typeof entered !== 'string' && entered.played[i]}
            {@const street = entered.played[i]}
            <ol class="moves">
              {#each street.moves as move, j}
                {@const s = street.states[j]}
                <li>
                  <strong>{seatName(s.toAct ?? 0)}</strong>
                  {moveText(move, s)}
                </li>
              {/each}
            </ol>
            {#if i > 0 && allIn(entered.played[i - 1].states.at(-1)!)}
              <p class="muted small">All-in: no more betting.</p>
            {/if}
          {/if}
        </div>
      {/if}
    {/each}

    {#if typeof entered === 'string'}
      <p class="error small">{entered}</p>
    {:else if active && active.state.toAct !== null}
      {@const s = active.state}
      {@const o = options(s)!}
      {@const potNow = s.pot + s.put[0] + s.put[1]}
      <div class="to-act">
        <p>
          <strong>{seatName(s.toAct!)}</strong> to act · pot {chips(potNow)}{o.call !== null
            ? ` · ${chips(o.call - s.put[s.toAct!])} to call`
            : ''}
        </p>
        <div class="buttons">
          {#if o.check}<button onclick={() => add({ type: 'check' })}>Check</button>{/if}
          {#if o.fold}<button onclick={() => add({ type: 'fold' })}>Fold</button>{/if}
          {#if o.call !== null}<button onclick={() => add({ type: 'call' })}>Call {chips(o.call - s.put[s.toAct!])}</button>{/if}
        </div>
        {#if o.bet}
          <div class="buttons">
            <input
              type="number"
              min={o.bet.min}
              max={o.bet.max}
              step="0.5"
              placeholder={o.call === null ? 'bet' : 'raise to'}
              bind:value={amount}
              onkeydown={(e) => e.key === 'Enter' && amount && add({ type: 'bet', to: amount })}
            />
            <button disabled={!amount} onclick={() => amount && add({ type: 'bet', to: amount })}
              >{o.call === null ? 'Bet' : 'Raise to'}</button
            >
            {#each quickSizes() as q}
              <button class="quick" title={chips(q.to)} onclick={() => (amount = q.to)}>{q.label}</button>
            {/each}
            <button onclick={() => add({ type: 'bet', to: o.bet!.max })}>All-in {chips(o.bet.max)}</button>
          </div>
        {/if}
      </div>
    {:else if handOver}
      <p class="muted small">The hand is over.</p>
    {:else if active && !allIn(active.state)}
      <p class="muted small">Enter the {['turn', 'river'][active.k]} card to go on, or review the hand as it is.</p>
    {/if}
    {#if moveError}<p class="error small">{moveError}</p>{/if}

    <div class="buttons end">
      <button onclick={undo} disabled={moves.every((ms) => ms.length === 0)}>Undo</button>
      <button
        class="primary"
        disabled={busy || typeof entered === 'string' || entered.played.length === 0 || entered.played[0].moves.length === 0}
        onclick={review}>Review hand</button
      >
    </div>
    {#if typeof entered !== 'string' && entered.hand.heroCards.length === 2}
      <p class="muted small">
        You hold
        {#each entered.hand.heroCards as c}<span class="mini" style:color={card(c).color}>{card(c).text}</span>{/each}
        as {seatName(m.hero)}.
      </p>
    {/if}
  </div>
{/if}

<style>
  .fields {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 12px;
    margin-bottom: 8px;
  }
  .fields label {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 13px;
    color: var(--muted);
  }
  .fields input {
    width: 80px;
  }
  input.cards {
    width: 140px;
    text-transform: none;
  }
  .street {
    margin-bottom: 10px;
  }
  .street-cards {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
  }
  .street-cards input {
    font-weight: 400;
  }
  .moves {
    margin: 6px 0 0;
    padding-left: 22px;
    font-size: 14px;
  }
  .to-act {
    border-top: 1px solid var(--line);
    padding-top: 8px;
  }
  .to-act p {
    margin: 0 0 6px;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: 6px;
  }
  .buttons input {
    width: 90px;
  }
  .quick {
    font-size: 12px;
    padding: 4px 7px;
  }
  .end {
    margin-top: 10px;
  }
  .mini {
    font-weight: 700;
    margin-left: 3px;
  }
  .error {
    color: #ff8a8a;
  }
  .small {
    font-size: 13px;
  }
  .muted {
    color: var(--muted);
  }
</style>
