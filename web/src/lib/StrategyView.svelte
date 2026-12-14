<script lang="ts">
  import type { ClassStrategy, NodeView } from './engine';
  import {
    RANKS,
    SUITS,
    SUIT_COLOR,
    SUIT_SYMBOL,
    actionColors,
    chips,
    classCombos,
    dealtStreet,
    gridClass,
    percent,
    startStreet,
  } from './cards';

  let {
    view,
    line,
    navigate,
    dealNote = '',
    explore = true,
    names = ['OOP', 'IP'],
    taken = null,
    mark = null,
  }: {
    view: NodeView;
    line: string[];
    navigate: (line: string[]) => void;
    dealNote?: string;
    /** False to show one decision only: no breadcrumbs, no following actions. */
    explore?: boolean;
    /** What to call [OOP, IP]. */
    names?: [string, string];
    /** The action actually taken here, to highlight. */
    taken?: string | null;
    /** A hand class to outline, and to show in the side panel when nothing is hovered. */
    mark?: string | null;
  } = $props();

  const colors = $derived(actionColors(view.actions));
  const byClass = $derived(Object.fromEntries(view.classes.map((c) => [c.class, c])) as Record<string, ClassStrategy>);
  const who = $derived(view.player === 0 ? names[0] : names[1]);
  let hovered: string | null = $state(null);
  const shown = $derived(hovered ?? mark);
  const detail = $derived(shown ? byClass[shown] : undefined);
  const dealing = $derived(view.deal.length > 0);
  // The street the next card opens: the turn after the flop, else the river.
  const nextStreet = $derived(view.board.length === 3 ? 'turn' : 'river');

  function crumb(step: string, i: number): string {
    const actor = view.actors[i];
    return actor === null ? `${dealtStreet(view.board, view.actors, i)} ${step[0]}${SUIT_SYMBOL[step[1]]}` : `${actor === 0 ? 'OOP' : 'IP'} ${step}`;
  }

  function randomCard() {
    navigate([...line, view.deal[Math.floor(Math.random() * view.deal.length)]]);
  }
</script>

<div class="strategy">
  {#if explore}
  <nav class="crumbs">
    <button class="crumb" class:current={line.length === 0} onclick={() => navigate([])}>{startStreet(view.board, view.actors)}</button>
    {#each line as step, i}
      <span class="sep">›</span>
      <button class="crumb" class:current={i === line.length - 1} onclick={() => navigate(line.slice(0, i + 1))}
        >{crumb(step, i)}</button
      >
    {/each}
    <span class="board">
      {#each view.board as card}
        <span class="mini" style:color={SUIT_COLOR[card[1]]}>{card[0]}{SUIT_SYMBOL[card[1]]}</span>
      {/each}
    </span>
  </nav>
  {/if}

  {#if dealing}
    <div class="deal">
      <header>
        <h2>Deal the {nextStreet}</h2>
        <span class="muted">pot {chips(view.pot)}</span>
      </header>
      <p class="muted">
        {dealNote || `Pick the ${nextStreet} card to see how both players continue. Every card was solved.`}
      </p>
      <div class="deck">
        {#each SUITS as suit}
          {#each RANKS as rank}
            {@const card = rank + suit}
            <button
              class="card"
              disabled={!view.deal.includes(card)}
              style:color={SUIT_COLOR[suit]}
              onclick={() => navigate([...line, card])}>{rank}{SUIT_SYMBOL[suit]}</button
            >
          {/each}
        {/each}
      </div>
      <button onclick={randomCard}>Random card</button>
      <button onclick={() => navigate(line.slice(0, -1))}>← Back</button>
    </div>
  {:else if view.player === null}
    <div class="ended">
      <h2>Hand over: {view.ended === 'fold' ? 'a player folded' : 'showdown'}</h2>
      <p>Final pot {chips(view.pot)}.</p>
      <button onclick={() => navigate(line.slice(0, -1))}>← Back</button>
    </div>
  {:else}
    <header>
      <h2>{who} to act</h2>
      <span class="muted">pot {chips(view.pot)}{view.to_call > 0 ? ` · ${chips(view.to_call)} to call` : ''}</span>
    </header>

    <div class="actions">
      {#each view.actions as action, i}
        <button
          class="action"
          class:taken={taken === action}
          disabled={!explore}
          onclick={() => navigate([...line, action])}
          title={explore ? 'Follow this line' : taken === action ? 'What was played' : ''}
        >
          <span class="swatch" style:background={colors[i]}></span>
          <span class="name">{action}</span>
          <span class="freq">{percent(view.overall[i])}</span>
        </button>
      {/each}
    </div>

    <div class="overall-bar">
      {#each view.overall as f, i}
        <div style:width="{f * 100}%" style:background={colors[i]}></div>
      {/each}
    </div>

    {#if view.classes.length === 0}
      <p class="muted">The solution never reaches this point.</p>
    {:else}
      <div class="body">
        <div class="grid" role="grid" tabindex="-1" onpointerleave={() => (hovered = null)}>
          {#each Array(13) as _, row}
            {#each Array(13) as _, col}
              {@const cls = gridClass(row, col)}
              {@const c = byClass[cls]}
              <div
                class="cell"
                class:empty={!c}
                class:mark={cls === mark}
                role="gridcell"
                tabindex="-1"
                onpointerenter={() => (hovered = cls)}
              >
                {#if c}
                  <div class="bars" style:height="{Math.min(1, c.combos / classCombos(cls)) * 100}%">
                    {#each c.freqs as f, i}
                      <div style:width="{f * 100}%" style:background={colors[i]}></div>
                    {/each}
                  </div>
                {/if}
                <span>{cls}</span>
              </div>
            {/each}
          {/each}
        </div>

        <aside class="detail">
          {#if detail}
            <h3>{detail.class}</h3>
            <p class="muted">{detail.combos.toFixed(2)} of {classCombos(detail.class)} combos still in range</p>
            {#each view.actions as action, i}
              <div class="detail-row">
                <span class="swatch" style:background={colors[i]}></span>
                <span>{action}</span>
                <span class="freq">{percent(detail.freqs[i])}</span>
              </div>
            {/each}
          {:else if shown}
            <h3>{shown}</h3>
            <p class="muted">Not in {who}'s range at this point.</p>
          {:else}
            <p class="muted">
              Hover a hand to see its strategy. Bar colours show how often each action is taken; bar height shows how
              much of the hand is still in {who}'s range here.
            </p>
            {#if explore}<p class="muted">Click an action above to see what happens next.</p>{/if}
          {/if}
        </aside>
      </div>
    {/if}
  {/if}
</div>

<style>
  .crumbs {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    margin-bottom: 12px;
  }
  .crumb {
    padding: 3px 8px;
    font-size: 13px;
  }
  .crumb.current {
    border-color: var(--accent);
  }
  .sep {
    color: var(--muted);
  }
  .board {
    display: flex;
    gap: 3px;
    margin-left: auto;
  }
  .mini {
    background: #10151f;
    border: 1px solid #39465e;
    border-radius: 4px;
    padding: 2px 5px;
    font-weight: 700;
    font-size: 14px;
  }
  .deck {
    display: grid;
    grid-template-columns: repeat(13, 1fr);
    gap: 3px;
    max-width: 620px;
    margin: 10px 0 12px;
  }
  .deck .card {
    padding: 6px 0;
    font-weight: 700;
    background: var(--panel-2);
  }
  .deck .card:disabled {
    opacity: 0.25;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 12px;
  }
  h2 {
    margin: 0 0 8px;
    font-size: 20px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: 8px;
  }
  .action {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 10px;
  }
  .action .freq {
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .swatch {
    width: 12px;
    height: 12px;
    border-radius: 3px;
    display: inline-block;
    flex: none;
  }
  .overall-bar {
    display: flex;
    height: 8px;
    border-radius: 4px;
    overflow: hidden;
    margin-bottom: 14px;
    background: var(--panel-2);
  }
  .body {
    display: flex;
    gap: 16px;
    align-items: flex-start;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(13, 1fr);
    gap: 2px;
    flex: 1;
    max-width: 620px;
  }
  .cell {
    position: relative;
    aspect-ratio: 1;
    background: #161b26;
    border-radius: 2px;
    overflow: hidden;
  }
  .cell.mark {
    outline: 2px solid #fff;
    outline-offset: -2px;
    z-index: 1;
  }
  .action.taken {
    border-color: #fff;
  }
  .action:disabled {
    cursor: default;
    opacity: 1;
  }
  .cell.empty span {
    color: #3c4558;
  }
  .bars {
    position: absolute;
    bottom: 0;
    left: 0;
    right: 0;
    display: flex;
  }
  .cell span {
    position: relative;
    display: block;
    text-align: center;
    font-size: 11px;
    font-weight: 600;
    padding-top: 32%;
    text-shadow: 0 0 3px #000;
    pointer-events: none;
  }
  .detail {
    width: 220px;
    flex: none;
    background: var(--panel-2);
    border-radius: 8px;
    padding: 12px;
  }
  .detail h3 {
    margin: 0;
    font-size: 22px;
  }
  .detail-row {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 3px 0;
  }
  .detail-row .freq {
    margin-left: auto;
    font-variant-numeric: tabular-nums;
  }
  .muted {
    color: var(--muted);
    font-size: 13px;
  }
  .ended {
    padding: 24px 0;
  }
</style>
