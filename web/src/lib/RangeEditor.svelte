<script lang="ts">
  import type { Engine, Preset } from './engine';
  import { classCombos, gridClass, rangeText } from './cards';

  let {
    engine,
    presets,
    text = $bindable(),
  }: { engine: Engine; presets: Preset[]; text: string } = $props();

  let weights: Record<string, number> = $state({});
  let combos = $state(0);
  let error = $state('');
  let paintWeight = $state(1);
  let painting: number | null = null;

  const preset = $derived(text.startsWith('@') ? presets.find((p) => '@' + p.id === text.trim()) : undefined);

  // Re-read the grid whenever the text changes (debounced while typing).
  $effect(() => {
    const current = text;
    const timer = setTimeout(async () => {
      try {
        const r = await engine.range(current);
        weights = r.classes;
        combos = r.combos;
        error = '';
      } catch (e) {
        error = (e as Error).message;
      }
    }, 150);
    return () => clearTimeout(timer);
  });

  function paint(cls: string, start: boolean) {
    if (start) painting = (weights[cls] ?? 0) >= paintWeight - 0.001 ? 0 : paintWeight;
    if (painting === null) return;
    weights = { ...weights, [cls]: painting };
    text = rangeText(weights);
  }
</script>

<svelte:window onpointerup={() => (painting = null)} />

<div class="editor">
  <div class="row">
    <select
      value={preset ? text.trim() : ''}
      onchange={(e) => {
        const v = (e.target as HTMLSelectElement).value;
        if (v) text = v;
      }}
    >
      <option value="">Custom range</option>
      {#each presets as p}
        <option value={'@' + p.id}>{p.name}</option>
      {/each}
    </select>
    <span class="combos">{combos.toFixed(1)} combos · {((combos / 1326) * 100).toFixed(1)}%</span>
  </div>

  <textarea rows="2" bind:value={text} spellcheck="false" placeholder="e.g. QQ+, AKs, AQo:0.5"></textarea>
  {#if error}<div class="error">{error}</div>{/if}
  {#if preset}
    <div class="hint">
      <span class="badge {preset.quality}">{preset.quality}</span>
      <a href={preset.source.split(' ')[0]} target="_blank" rel="noreferrer">source</a>
      {#if preset.notes}<span title={preset.notes}> · notes ⓘ</span>{/if}
    </div>
  {/if}

  <div class="grid" role="grid">
    {#each Array(13) as _, row}
      {#each Array(13) as _, col}
        {@const cls = gridClass(row, col)}
        {@const w = weights[cls] ?? 0}
        <div
          class="cell"
          class:pair={row === col}
          role="gridcell"
          tabindex="-1"
          title="{cls}: {Math.round(w * 100)}% ({(w * classCombos(cls)).toFixed(1)} combos)"
          onpointerdown={(e) => {
            e.preventDefault();
            paint(cls, true);
          }}
          onpointerenter={() => paint(cls, false)}
        >
          <div class="fill" style:height="{w * 100}%"></div>
          <span>{cls}</span>
        </div>
      {/each}
    {/each}
  </div>

  <div class="row paint">
    <span>Paint at</span>
    {#each [1, 0.75, 0.5, 0.25] as w}
      <button class:active={paintWeight === w} onclick={() => (paintWeight = w)}>{w * 100}%</button>
    {/each}
    <button class="clear" onclick={() => (text = '')}>Clear</button>
  </div>
</div>

<style>
  .editor {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  select {
    flex: 1;
    min-width: 0;
    text-overflow: ellipsis;
  }
  .combos {
    color: var(--muted);
    font-size: 12px;
    white-space: nowrap;
  }
  textarea {
    width: 100%;
    resize: vertical;
    font-family: ui-monospace, monospace;
    font-size: 12px;
  }
  .hint {
    font-size: 12px;
    color: var(--muted);
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .badge {
    padding: 1px 6px;
    border-radius: 8px;
    font-size: 11px;
    background: #444;
  }
  .badge.solver {
    background: #24553a;
  }
  .badge.simplified {
    background: #5a4a1e;
  }
  .badge.derived {
    background: #4a2e5a;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(13, 1fr);
    gap: 1px;
    user-select: none;
    touch-action: none;
  }
  .cell {
    position: relative;
    aspect-ratio: 1;
    background: var(--panel-2);
    cursor: pointer;
    overflow: hidden;
  }
  .cell.pair {
    background: #232a38;
  }
  .fill {
    position: absolute;
    bottom: 0;
    left: 0;
    right: 0;
    background: var(--accent);
    opacity: 0.75;
  }
  .cell span {
    position: relative;
    font-size: 9px;
    display: block;
    text-align: center;
    padding-top: 30%;
    pointer-events: none;
  }
  .paint {
    font-size: 12px;
    color: var(--muted);
  }
  .paint button {
    padding: 2px 8px;
  }
  .paint button.active {
    border-color: var(--accent);
    color: var(--text);
  }
  .clear {
    margin-left: auto;
  }
</style>
