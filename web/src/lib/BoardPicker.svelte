<script lang="ts">
  import { RANKS, SUITS, SUIT_COLOR, SUIT_SYMBOL } from './cards';

  let { board = $bindable() }: { board: string[] } = $props();

  function toggle(card: string) {
    if (board.includes(card)) board = board.filter((c) => c !== card);
    else if (board.length < 5) board = [...board, card];
  }
</script>

<div class="board">
  <div class="selected">
    {#each Array(5) as _, i}
      {@const card = board[i]}
      <button
        class="slot"
        class:filled={!!card}
        title={card ? 'Remove' : 'Pick a card below'}
        onclick={() => card && toggle(card)}
        style:color={card ? SUIT_COLOR[card[1]] : undefined}
      >
        {#if card}{card[0]}{SUIT_SYMBOL[card[1]]}{:else}?{/if}
      </button>
    {/each}
    <button class="clear" onclick={() => (board = [])} disabled={board.length === 0}>Clear</button>
  </div>
  <div class="deck">
    {#each SUITS as suit}
      {#each RANKS as rank}
        {@const card = rank + suit}
        <button
          class="card"
          class:picked={board.includes(card)}
          disabled={!board.includes(card) && board.length >= 5}
          style:color={SUIT_COLOR[suit]}
          onclick={() => toggle(card)}>{rank}{SUIT_SYMBOL[suit]}</button
        >
      {/each}
    {/each}
  </div>
</div>

<style>
  .selected {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-bottom: 8px;
  }
  .slot {
    width: 44px;
    height: 58px;
    border-radius: 6px;
    border: 1px dashed var(--line);
    background: var(--panel-2);
    font-size: 20px;
    font-weight: 700;
    color: var(--muted);
  }
  .slot.filled {
    border: 1px solid var(--line);
    background: #1d2433;
  }
  .clear {
    margin-left: auto;
  }
  .deck {
    display: grid;
    grid-template-columns: repeat(13, 1fr);
    gap: 2px;
  }
  .card {
    padding: 3px 0;
    font-size: 11px;
    font-weight: 600;
    background: var(--panel-2);
    border: 1px solid transparent;
    border-radius: 3px;
  }
  .card.picked {
    background: #2e3a52;
    border-color: var(--accent);
  }
  .card:disabled {
    opacity: 0.35;
  }
</style>
