<script lang="ts">
  import type { Deal, Engine, Grade, Graded, TrainerState } from './engine';
  import { SUIT_COLOR, SUIT_SYMBOL, actionColors, chips, dealtStreet, percent } from './cards';

  let { engine }: { engine: Engine } = $props();

  const GRADE_TEXT: Record<Grade, string> = {
    best: 'Best',
    correct: 'Correct',
    inaccuracy: 'Inaccuracy',
    mistake: 'Mistake',
    blunder: 'Blunder',
  };

  let playAs = $state('any');
  let deal = $state<Deal | null>(null);
  let current = $state<TrainerState | null>(null);
  let feedback = $state<Graded | null>(null);
  let busy = $state(false);
  let error = $state('');
  let stats = $state({ hands: 0, decisions: 0, good: 0, lossPct: 0, net: 0, grades: {} as Record<string, number> });

  const hero = $derived(deal?.hero ?? 0);
  const heroName = $derived(hero === 0 ? 'OOP' : 'IP');

  function cards(text: string): { rank: string; suit: string }[] {
    return [0, 2].map((i) => ({ rank: text[i], suit: text[i + 1] }));
  }

  async function newHand() {
    busy = true;
    error = '';
    feedback = null;
    try {
      deal = await engine.deal(playAs);
      current = deal;
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  async function choose(action: string) {
    if (!deal || !current || busy || current.ended) return;
    busy = true;
    try {
      const reply = await engine.answer(deal, current.line, action);
      feedback = reply.graded;
      current = reply;
      stats.decisions += 1;
      stats.lossPct += reply.graded.loss_pct;
      stats.grades[reply.graded.grade] = (stats.grades[reply.graded.grade] ?? 0) + 1;
      if (reply.graded.grade === 'best' || reply.graded.grade === 'correct') stats.good += 1;
      if (reply.ended) {
        stats.hands += 1;
        stats.net += reply.result ?? 0;
      }
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }

  function onKey(e: KeyboardEvent) {
    if (e.target instanceof Element && e.target.closest('input, textarea, select')) return;
    const n = Number(e.key);
    if (current && !current.ended && current.actions && n >= 1 && n <= current.actions.length) {
      choose(current.actions[n - 1]);
    } else if ((e.key === ' ' || e.key.toLowerCase() === 'n') && (!current || current.ended)) {
      e.preventDefault();
      newHand();
    }
  }

  function resultText(s: TrainerState): string {
    const r = s.result ?? 0;
    if (s.ended === 'street') return 'On to the turn: the library covers the flop. Solve any turn from the Strategy tab.';
    if (s.ended === 'fold') {
      const heroFolded = s.actors[s.actors.length - 1] === hero;
      if (heroFolded) return r < 0 ? `You folded, losing the ${chips(-r)} you bet.` : 'You folded.';
      return `Your opponent folded. You win ${chips(r)}.`;
    }
    if (s.outcome === 'won') return `Showdown: your hand wins. You win ${chips(r)}.`;
    if (s.outcome === 'split') return `Showdown: split pot. You get ${chips(r)}.`;
    return r < 0 ? `Showdown: your opponent's hand wins. You lose the ${chips(-r)} you bet.` : "Showdown: your opponent's hand wins.";
  }

  /** "OOP: Check", "IP (you): Bet 1.82", "Turn: Q♥": who did what, in order. */
  function describe(s: TrainerState): string[] {
    return s.line.map((step, i) => {
      const actor = s.actors[i];
      if (actor === null) return `${dealtStreet(s.board, s.actors, i)}: ${step[0]}${SUIT_SYMBOL[step[1]]}`;
      return `${actor === 0 ? 'OOP' : 'IP'}${actor === hero ? ' (you)' : ''}: ${step}`;
    });
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="trainer">
  <div class="toolbar">
    <div class="seg">
      <span class="muted">Play as</span>
      {#each [['any', 'Either'], ['0', 'OOP'], ['1', 'IP']] as [value, label]}
        <button class:active={playAs === value} onclick={() => (playAs = value)}>{label}</button>
      {/each}
    </div>
    <button class="primary" onclick={newHand} disabled={busy}>{deal ? 'Next hand' : 'Deal a hand'}</button>
    <div class="stats">
      <span><strong>{stats.hands}</strong> hands</span>
      <span><strong>{stats.decisions}</strong> decisions</span>
      <span
        ><strong>{stats.decisions ? Math.round((stats.good / stats.decisions) * 100) : 0}%</strong> best or correct</span
      >
      <span
        ><strong>{stats.decisions ? (stats.lossPct / stats.decisions).toFixed(1) : '0.0'}%</strong> avg EV loss (of pot)</span
      >
      <span class:pos={stats.net > 0} class:neg={stats.net < 0}
        ><strong>{stats.net > 0 ? '+' : ''}{chips(stats.net)}</strong> net</span
      >
    </div>
  </div>

  {#if error}<div class="error-box">{error}</div>{/if}

  {#if !deal || !current}
    <div class="intro">
      <h2>Practise against the solution</h2>
      <p class="muted">
        You get a hand from your range; the opponent plays the GTO strategy. Each decision is graded by how much EV it
        gives up against the best option for your exact hand.
      </p>
      <p class="muted">Keys: 1–9 to pick an action, Space or N for the next hand.</p>
    </div>
  {:else}
    <div class="table">
      <div class="board">
        {#each current.board as card}
          <span class="card" style:color={SUIT_COLOR[card[1]]}>{card[0]}{SUIT_SYMBOL[card[1]]}</span>
        {/each}
      </div>
      <div class="pot">Pot {chips(current.pot)}</div>

      <div class="seats">
        <div class="seat">
          <div class="who">Opponent ({hero === 0 ? 'IP' : 'OOP'})</div>
          <div class="hand">
            {#if current.ended}
              {#each cards(deal.villain_hand) as c}
                <span class="card" style:color={SUIT_COLOR[c.suit]}>{c.rank}{SUIT_SYMBOL[c.suit]}</span>
              {/each}
            {:else}
              <span class="card back"></span><span class="card back"></span>
            {/if}
          </div>
        </div>
        <div class="seat you">
          <div class="who">You ({heroName})</div>
          <div class="hand">
            {#each cards(deal.hero_hand) as c}
              <span class="card big" style:color={SUIT_COLOR[c.suit]}>{c.rank}{SUIT_SYMBOL[c.suit]}</span>
            {/each}
          </div>
        </div>
      </div>

      <ol class="history">
        {#each describe(current) as step}<li>{step}</li>{/each}
        {#if current.line.length === 0}<li class="muted">You act first.</li>{/if}
      </ol>
    </div>

    {#if feedback}
      {@const colors = actionColors(feedback.actions)}
      <div class="feedback {feedback.grade}">
        <div class="verdict">
          <span class="grade">{GRADE_TEXT[feedback.grade]}</span>
          <span>
            You chose <strong>{feedback.actions[feedback.chosen]}</strong>.
            {#if feedback.loss > 0.005}
              EV loss {chips(feedback.loss)} ({feedback.loss_pct.toFixed(1)}% of the pot).
            {:else}
              No EV lost.
            {/if}
          </span>
        </div>
        <table>
          <thead><tr><th>Action</th><th>GTO with this hand</th><th>EV</th></tr></thead>
          <tbody>
            {#each feedback.actions as action, i}
              <tr class:chosen={i === feedback.chosen}>
                <td><span class="swatch" style:background={colors[i]}></span>{action}</td>
                <td>
                  <div class="freq">
                    <div class="bar"><div style:width="{feedback.freqs[i] * 100}%" style:background={colors[i]}></div></div>
                    {percent(feedback.freqs[i], 0)}
                  </div>
                </td>
                <td class="ev">{chips(feedback.evs[i])}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if feedback.reached < 0.02}
          <p class="muted small">
            The solution almost never has this hand here, so its frequencies for it don't mean much; the grade uses EV.
          </p>
        {/if}
        <p class="muted small">EV counts the starting pot as no one's yet: folding is worth minus what you've bet.</p>
      </div>
    {/if}

    {#if current.ended}
      <div class="result" class:pos={current.outcome === 'won'} class:neg={current.outcome === 'lost'}>
        <span>{resultText(current)}</span>
        <button onclick={newHand}>Next hand</button>
      </div>
    {:else if current.actions}
      <div class="prompt">
        <div>
          Your move{current.to_call ? `: ${chips(current.to_call)} to call` : ''}.
        </div>
        <div class="choices">
          {#each current.actions as action, i}
            <button onclick={() => choose(action)} disabled={busy}>
              <span class="key">{i + 1}</span>{action}
            </button>
          {/each}
        </div>
      </div>
    {/if}
  {/if}
</div>

<style>
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    margin-bottom: 14px;
  }
  .seg {
    display: flex;
    gap: 4px;
    align-items: center;
  }
  .seg button.active {
    border-color: var(--accent);
  }
  .primary {
    background: var(--accent);
    color: #fff;
    border: none;
    font-weight: 700;
    padding: 8px 18px;
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 14px;
    font-size: 13px;
    color: var(--muted);
  }
  .stats strong {
    color: var(--text);
  }
  .pos strong,
  .pos {
    color: #5fd38d;
  }
  .neg strong,
  .neg {
    color: #ff8a8a;
  }
  .intro {
    padding: 40px 20px;
    text-align: center;
    max-width: 560px;
    margin: 0 auto;
  }
  .table {
    background: radial-gradient(ellipse at center, #1d4a35 0%, #143426 70%);
    border: 1px solid #2c5a44;
    border-radius: 18px;
    padding: 18px;
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 12px 24px;
    max-width: 760px;
  }
  .board {
    display: flex;
    gap: 6px;
  }
  .pot {
    align-self: center;
    font-weight: 700;
  }
  .seats {
    display: flex;
    gap: 28px;
    grid-column: 1 / -1;
  }
  .who {
    font-size: 12px;
    color: #b9d6c6;
    margin-bottom: 4px;
  }
  .hand {
    display: flex;
    gap: 4px;
  }
  .card {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 54px;
    border-radius: 6px;
    background: #10151f;
    border: 1px solid #39465e;
    font-weight: 700;
    font-size: 18px;
  }
  .card.big {
    width: 50px;
    height: 68px;
    font-size: 22px;
  }
  .card.back {
    background: repeating-linear-gradient(45deg, #2a3f8f, #2a3f8f 4px, #233577 4px, #233577 8px);
  }
  .history {
    grid-column: 1 / -1;
    margin: 0;
    padding-left: 20px;
    font-size: 14px;
  }
  .feedback {
    margin-top: 14px;
    max-width: 760px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-left: 5px solid var(--line);
    border-radius: 10px;
    padding: 12px 14px;
  }
  .feedback.best {
    border-left-color: #2fbf71;
  }
  .feedback.correct {
    border-left-color: #3aa7a0;
  }
  .feedback.inaccuracy {
    border-left-color: #e3c34a;
  }
  .feedback.mistake {
    border-left-color: #f08a3c;
  }
  .feedback.blunder {
    border-left-color: #e5484d;
  }
  .verdict {
    display: flex;
    gap: 10px;
    align-items: baseline;
    margin-bottom: 8px;
  }
  .grade {
    font-weight: 800;
    font-size: 18px;
  }
  .best .grade {
    color: #2fbf71;
  }
  .correct .grade {
    color: #3aa7a0;
  }
  .inaccuracy .grade {
    color: #e3c34a;
  }
  .mistake .grade {
    color: #f08a3c;
  }
  .blunder .grade {
    color: #e5484d;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    font-size: 14px;
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--muted);
    font-size: 12px;
    padding: 4px 6px;
  }
  td {
    padding: 4px 6px;
    border-top: 1px solid var(--line);
  }
  tr.chosen td {
    background: #222b3d;
    font-weight: 700;
  }
  .swatch {
    width: 10px;
    height: 10px;
    border-radius: 2px;
    display: inline-block;
    margin-right: 6px;
  }
  .freq {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .bar {
    width: 120px;
    height: 8px;
    background: var(--panel-2);
    border-radius: 4px;
    overflow: hidden;
  }
  .bar div {
    height: 100%;
  }
  .ev {
    font-variant-numeric: tabular-nums;
  }
  .small {
    font-size: 12px;
    margin: 8px 0 0;
  }
  .muted {
    color: var(--muted);
  }
  .result {
    margin-top: 14px;
    font-size: 16px;
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .result button {
    margin-left: 10px;
  }
  .prompt {
    margin-top: 14px;
  }
  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 8px;
  }
  .choices button {
    padding: 10px 16px;
    font-size: 15px;
    font-weight: 600;
  }
  .key {
    display: inline-block;
    font-size: 11px;
    color: var(--muted);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 4px;
    margin-right: 8px;
  }
  .error-box {
    background: #4a1f25;
    border: 1px solid #8e3b47;
    padding: 8px 12px;
    border-radius: 6px;
    margin-bottom: 12px;
  }
</style>
