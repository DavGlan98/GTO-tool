<script lang="ts">
  import { onMount } from 'svelte';
  import BoardPicker from './lib/BoardPicker.svelte';
  import RangeEditor from './lib/RangeEditor.svelte';
  import StrategyView from './lib/StrategyView.svelte';
  import TrainerView from './lib/TrainerView.svelte';
  import { Engine, type NodeView, type Preset, type Progress } from './lib/engine';
  import { chips } from './lib/cards';

  const engine = new Engine();
  let presets: Preset[] = $state([]);

  // The spot.
  let board = $state(['Qs', '8d', '4c', '2h', '7s']);
  let pot = $state(5.5);
  let stack = $state(97.5);
  let ranges = $state({ oop: '@bb-call-vs-btn', ip: '@btn-rfi' });
  let rangeTab = $state<'oop' | 'ip'>('oop');
  let oopBets = $state('33, 75, 150');
  let ipBets = $state('33, 75, 150');
  let raises = $state('100');
  let flopOopBets = $state('33');
  let flopIpBets = $state('33');
  let flopRaises = $state('');
  let turnOopBets = $state('66');
  let turnIpBets = $state('66');
  let turnRaises = $state('');
  let allIn = $state(true);
  let maxRaises = $state(3);
  let target = $state(0.3);
  let maxIterations = $state(1000);

  // The solve.
  let status = $state<'idle' | 'solving' | 'done'>('idle');
  let error = $state('');
  let progress: Progress | null = $state(null);
  let solvedPot = $state(0);
  let solveCount = $state(0);
  let tab = $state<'strategy' | 'trainer'>('strategy');
  let solvedSettings = $state('');
  let line: string[] = $state([]);
  let view: NodeView | null = $state(null);

  const settings = $derived(
    JSON.stringify([
      board,
      pot,
      stack,
      ranges,
      oopBets,
      ipBets,
      raises,
      flopOopBets,
      flopIpBets,
      flopRaises,
      turnOopBets,
      turnIpBets,
      turnRaises,
      allIn,
      maxRaises,
    ]),
  );
  const stale = $derived(status === 'done' && settings !== solvedSettings);

  onMount(async () => {
    presets = await engine.presets();
  });

  async function solve() {
    error = '';
    if (board.length < 3) {
      error = 'Pick three board cards for a flop spot, four for the turn, or five for the river.';
      return;
    }
    status = 'solving';
    progress = null;
    view = null;
    line = [];
    const snapshot = settings;
    try {
      progress = await engine.solve(
        {
          board: board.join(''),
          pot,
          stack,
          oop: ranges.oop,
          ip: ranges.ip,
          oop_bets: oopBets,
          ip_bets: ipBets,
          oop_raises: raises,
          ip_raises: raises,
          allin: allIn ? 'yes' : 'no',
          flop_oop_bets: flopOopBets,
          flop_ip_bets: flopIpBets,
          flop_oop_raises: flopRaises,
          flop_ip_raises: flopRaises,
          flop_allin: allIn ? 'yes' : 'no',
          turn_oop_bets: turnOopBets,
          turn_ip_bets: turnIpBets,
          turn_oop_raises: turnRaises,
          turn_ip_raises: turnRaises,
          turn_allin: allIn ? 'yes' : 'no',
          max_raises: maxRaises,
        },
        target,
        maxIterations,
        (p) => (progress = p),
      );
      solvedPot = pot;
      solveCount += 1;
      solvedSettings = snapshot;
      status = 'done';
      await navigate([]);
    } catch (e) {
      error = (e as Error).message;
      status = 'idle';
    }
  }

  async function navigate(next: string[]) {
    try {
      view = await engine.view(next);
      line = next;
    } catch (e) {
      error = (e as Error).message;
    }
  }

  const share = (ev: number) => ev + solvedPot / 2;
</script>

<header class="top">
  <h1>♠ GTO Tool</h1>
  <span class="muted">Heads-up no-limit hold'em postflop solver · runs entirely in your browser</span>
</header>

<main>
  <section class="setup">
    <div class="panel">
      <h3>Board</h3>
      <BoardPicker bind:board />
      <p class="muted small">
        Three cards to start on the flop, four for the turn, five for the river. Every later card is solved too.
      </p>
    </div>

    <div class="panel">
      <h3>Pot and stacks</h3>
      <div class="fields">
        <label>Pot <input type="number" min="0.1" step="0.5" bind:value={pot} /></label>
        <label>Effective stack <input type="number" min="0" step="1" bind:value={stack} /></label>
      </div>
      <p class="muted small">In big blinds or chips, whichever you like. Stack is what each player has behind.</p>
    </div>

    <div class="panel">
      <h3>Ranges</h3>
      <div class="tabs">
        <button class:active={rangeTab === 'oop'} onclick={() => (rangeTab = 'oop')}>OOP (acts first)</button>
        <button class:active={rangeTab === 'ip'} onclick={() => (rangeTab = 'ip')}>IP (acts last)</button>
      </div>
      {#if rangeTab === 'oop'}
        <RangeEditor {engine} {presets} bind:text={ranges.oop} />
      {:else}
        <RangeEditor {engine} {presets} bind:text={ranges.ip} />
      {/if}
      <p class="muted small">
        Enter what each player holds at the start of the spot. The preflop presets are a rough start: after the flop,
        ranges are usually much narrower.
      </p>
    </div>

    {#if board.length === 3}
      <div class="panel">
        <h3>Flop bet sizes <span class="muted small">(% of pot)</span></h3>
        <div class="fields">
          <label>OOP bets <input bind:value={flopOopBets} /></label>
          <label>IP bets <input bind:value={flopIpBets} /></label>
          <label>Raises <input bind:value={flopRaises} placeholder="none" /></label>
        </div>
        <p class="muted small">
          A flop spot solves every turn and river too, so it is large: keep to one or two sizes per street, few raises,
          and narrow ranges. A spot too big for your browser says so before solving.
        </p>
      </div>
    {/if}

    {#if board.length === 3 || board.length === 4}
      <div class="panel">
        <h3>Turn bet sizes <span class="muted small">(% of pot)</span></h3>
        <div class="fields">
          <label>OOP bets <input bind:value={turnOopBets} /></label>
          <label>IP bets <input bind:value={turnIpBets} /></label>
          <label>Raises <input bind:value={turnRaises} placeholder="none" /></label>
        </div>
        <p class="muted small">Each turn size multiplies the work: every river card gets its own river tree.</p>
      </div>
    {/if}

    <div class="panel">
      <h3>{board.length < 5 ? 'River bet sizes' : 'Bet sizes'} <span class="muted small">(% of pot)</span></h3>
      <div class="fields">
        <label>OOP bets <input bind:value={oopBets} /></label>
        <label>IP bets <input bind:value={ipBets} /></label>
        <label>Raises <input bind:value={raises} /></label>
        <label>Max bets + raises <input type="number" min="1" max="6" bind:value={maxRaises} /></label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={allIn} /> Always allow all-in</label>
    </div>

    <div class="panel">
      <h3>Accuracy</h3>
      <div class="fields">
        <label>Stop at exploitability (% pot) <input type="number" min="0.01" step="0.1" bind:value={target} /></label>
        <label>Max iterations <input type="number" min="10" step="100" bind:value={maxIterations} /></label>
      </div>
    </div>
  </section>

  <section class="results">
    <div class="solve-bar">
      {#if status === 'solving'}
        <button class="primary" onclick={() => engine.stop()}>Stop</button>
      {:else}
        <button class="primary" onclick={solve}>{status === 'done' ? 'Solve again' : 'Solve'}</button>
      {/if}
      {#if progress}
        <div class="progress">
          <div>
            <strong>{progress.exploitability.toFixed(2)}%</strong>
            <span class="muted">exploitability (target {target}%) · {progress.iterations} iterations</span>
          </div>
          <div class="meter">
            <div
              style:width="{Math.min(100, Math.max(0, (Math.log(100 / progress.exploitability) / Math.log(100 / target)) * 100))}%"
            ></div>
          </div>
        </div>
      {/if}
    </div>

    {#if error}<div class="error-box">{error}</div>{/if}
    {#if stale}<div class="note">Settings changed since this solve. Press "Solve again" to update.</div>{/if}

    {#if status === 'done' && progress}
      <p class="ev">
        Expected share of the {chips(solvedPot)} pot:
        <strong>OOP {chips(share(progress.ev[0]))}</strong> ({((share(progress.ev[0]) / solvedPot) * 100).toFixed(1)}%) ·
        <strong>IP {chips(share(progress.ev[1]))}</strong> ({((share(progress.ev[1]) / solvedPot) * 100).toFixed(1)}%)
      </p>
    {/if}

    {#if status === 'done' && view}
      <div class="view-tabs">
        <button class:active={tab === 'strategy'} onclick={() => (tab = 'strategy')}>Strategy</button>
        <button class:active={tab === 'trainer'} onclick={() => (tab = 'trainer')}>Trainer</button>
      </div>
      {#if tab === 'strategy'}
        <StrategyView {view} {line} {navigate} />
      {:else}
        {#key solveCount}
          <TrainerView {engine} />
        {/key}
      {/if}
    {:else if status === 'idle'}
      <div class="empty">
        <h2>Set up a spot and press Solve</h2>
        <p class="muted">
          The solver computes the game-theory-optimal strategy for both players from scratch: no stored answers. It
          stops once a perfect opponent could win less than the target share of the pot.
        </p>
      </div>
    {:else if status === 'solving'}
      <div class="empty"><p class="muted">Solving…</p></div>
    {/if}
  </section>
</main>

<style>
  .top {
    display: flex;
    align-items: baseline;
    gap: 16px;
    padding: 12px 20px;
    border-bottom: 1px solid var(--line);
  }
  h1 {
    margin: 0;
    font-size: 20px;
  }
  main {
    display: flex;
    gap: 20px;
    padding: 16px 20px;
    align-items: flex-start;
  }
  .setup {
    width: 400px;
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .results {
    flex: 1;
    min-width: 0;
  }
  .panel {
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 12px;
  }
  h3 {
    margin: 0 0 10px;
    font-size: 14px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: #aab4c8;
  }
  .fields {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 12px;
    color: var(--muted);
  }
  label.check {
    flex-direction: row;
    align-items: center;
    margin-top: 8px;
  }
  .tabs {
    display: flex;
    gap: 4px;
    margin-bottom: 8px;
  }
  .tabs button {
    flex: 1;
  }
  .tabs button.active {
    border-color: var(--accent);
    color: var(--text);
  }
  .small {
    font-size: 12px;
    margin: 8px 0 0;
  }
  .muted {
    color: var(--muted);
  }
  .solve-bar {
    display: flex;
    align-items: center;
    gap: 16px;
    margin-bottom: 12px;
  }
  .primary {
    background: var(--accent);
    color: #fff;
    border: none;
    font-weight: 700;
    padding: 10px 28px;
    font-size: 15px;
  }
  .progress {
    flex: 1;
    max-width: 480px;
  }
  .meter {
    height: 6px;
    background: var(--panel-2);
    border-radius: 3px;
    margin-top: 4px;
    overflow: hidden;
  }
  .meter div {
    height: 100%;
    background: var(--accent);
    transition: width 0.15s;
  }
  .error-box {
    background: #4a1f25;
    border: 1px solid #8e3b47;
    padding: 8px 12px;
    border-radius: 6px;
    margin-bottom: 12px;
  }
  .note {
    background: #3d3517;
    padding: 8px 12px;
    border-radius: 6px;
    margin-bottom: 12px;
  }
  .ev {
    margin: 0 0 14px;
  }
  .view-tabs {
    display: flex;
    gap: 4px;
    margin-bottom: 14px;
    border-bottom: 1px solid var(--line);
  }
  .view-tabs button {
    border: none;
    border-bottom: 2px solid transparent;
    border-radius: 0;
    background: none;
    padding: 8px 16px;
    font-weight: 600;
    color: var(--muted);
  }
  .view-tabs button.active {
    color: var(--text);
    border-bottom-color: var(--accent);
  }
  .empty {
    padding: 60px 20px;
    text-align: center;
    max-width: 560px;
    margin: 0 auto;
  }
  @media (max-width: 980px) {
    main {
      flex-direction: column;
    }
    .setup {
      width: 100%;
    }
  }
</style>
