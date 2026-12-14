<script lang="ts">
  // Stepping through a played hand. Each street is solved when the hand gets
  // there: the flop from the preflop ranges, each later street from the
  // ranges the solved line leaves, with the sizes actually used. Every
  // decision's view (and, for the hero, its grade) is saved as soon as its
  // street is solved, so moving back never solves again.
  import { onMount, untrack } from 'svelte';
  import StrategyView from './StrategyView.svelte';
  import type { Engine, Grade, HandReport, NodeView, Progress } from './engine';
  import { SUIT_COLOR, SUIT_SYMBOL, actionColors, chips, handClass, percent } from './cards';
  import { type Matchup, type Move, type PlayedStreet, type StreetState, allIn, moveLabel, moveText, solveSizes } from './review';

  let {
    engine,
    matchup: m,
    heroCards,
    played,
    target,
    maxIterations,
  }: {
    engine: Engine;
    matchup: Matchup;
    heroCards: string[];
    played: PlayedStreet[];
    target: number;
    maxIterations: number;
  } = $props();

  interface Step {
    street: number;
    actor: 0 | 1;
    move: Move;
    /** The street before the move. */
    before: StreetState;
    /** The solver's action for the move. */
    label: string;
    view: NodeView;
    /** The hero's hand at their own decisions. */
    report: HandReport | null;
  }

  type Status = { state: 'waiting' | 'solving' | 'done' | 'error'; progress: Progress | null; error?: string };

  let steps: Step[] = $state([]);
  let current = $state(0);
  let stopped = false;

  // The app mounts a new review for each hand, so these never change.
  const heroHand = $derived(heroCards.join(''));
  const heroClass = $derived(handClass(heroCards));
  const names: [string, string] = $derived([
    `${m.seats[0]}${m.hero === 0 ? ' (you)' : ''}`,
    `${m.seats[1]}${m.hero === 1 ? ' (you)' : ''}`,
  ]);
  const keep: Record<string, string> = $derived({ [m.hero === 0 ? 'keep_oop' : 'keep_ip']: heroHand });

  /** The streets the review solves: those with betting, up to an all-in. */
  const reviewed = $derived(
    played.filter((s, k) => s.moves.length > 0 && !(k > 0 && allIn(played[k - 1].states.at(-1)!))),
  );
  let statuses: Status[] = $state(untrack(() => reviewed.map(() => ({ state: 'waiting', progress: null }))));

  onMount(() => {
    run();
    return () => {
      stopped = true;
      engine.stop();
    };
  });

  const asLines = (params: Record<string, string>) =>
    Object.entries(params)
      .map(([k, v]) => `${k}=${v}`)
      .join('\n');

  async function run() {
    let params: Record<string, string | number> | string = {
      board: played[0].board.join(''),
      pot: m.pot,
      stack: m.stack,
      oop: m.ranges[0],
      ip: m.ranges[1],
      ...solveSizes(played, 0),
      ...keep,
    };
    for (let k = 0; k < reviewed.length; k++) {
      const street = reviewed[k];
      const status = statuses[k];
      try {
        status.state = 'solving';
        // Later streets solve in seconds, so they can be solved more exactly.
        const goal = k === 0 ? target : Math.min(target, 0.2);
        await engine.solve(params, goal, maxIterations, (p) => (status.progress = p));
        if (stopped) return;
        status.state = 'done';
        const line: string[] = [];
        for (const [i, move] of street.moves.entries()) {
          const before = street.states[i];
          const view = await engine.view(line);
          const label = moveLabel(move, before, view.actions);
          if (!label) throw new Error(`The solver has no ${moveText(move, before)} here (it offers ${view.actions.join(', ')}).`);
          const actor = before.toAct as 0 | 1;
          const report = actor === m.hero ? await engine.review(line, heroHand, label) : null;
          steps.push({ street: k, actor, move, before, label, view, report });
          line.push(label);
        }
        const next = reviewed[k + 1];
        if (!next) return;
        const card = next.board.at(-1)!;
        const sub = await engine.subgame([...line, card], keep);
        params = `${sub}\n${asLines(solveSizes(played, played.indexOf(next)))}\n${asLines(keep)}`;
      } catch (e) {
        if (stopped) return;
        status.state = 'error';
        status.error = (e as Error).message;
        for (const later of statuses.slice(k + 1)) later.state = 'error';
        return;
      }
    }
  }

  const step = $derived(steps[current]);
  const solvingStreet = $derived(statuses.findIndex((s) => s.state === 'solving'));
  const heroSteps = $derived(steps.filter((s) => s.report));
  // Losses on plays graded best or correct are mixing and solver noise, not mistakes.
  const errors = $derived(heroSteps.filter((s) => !['best', 'correct'].includes(s.report!.grade!)));
  const totalLoss = $derived(errors.reduce((sum, s) => sum + (s.report!.loss ?? 0), 0));

  const GRADE_TEXT: Record<Grade, string> = {
    best: 'Best',
    correct: 'Correct',
    inaccuracy: 'Inaccuracy',
    mistake: 'Mistake',
    blunder: 'Blunder',
  };

  function onkey(e: KeyboardEvent) {
    if ((e.target as HTMLElement).closest('input, select, textarea')) return;
    if (e.key === 'ArrowRight') current = Math.min(steps.length - 1, current + 1);
    if (e.key === 'ArrowLeft') current = Math.max(0, current - 1);
  }

  const card = (c: string) => ({ text: `${c[0]}${SUIT_SYMBOL[c[1]]}`, color: SUIT_COLOR[c[1]] });
  const meter = (p: Progress) =>
    Math.min(100, Math.max(0, (Math.log(100 / p.exploitability) / Math.log(100 / target)) * 100));
</script>

<svelte:window onkeydown={onkey} />

<div class="review">
  <header class="hand">
    <div>
      <strong>{names[m.hero]}</strong> with
      {#each heroCards as c}<span class="mini" style:color={card(c).color}>{card(c).text}</span>{/each}
      vs {m.seats[1 - m.hero]}
    </div>
    {#if heroSteps.length > 0}
      <div class="muted">
        {heroSteps.length} decision{heroSteps.length === 1 ? '' : 's'} reviewed ·
        {errors.length === 0 ? 'no errors' : `${errors.length} error${errors.length === 1 ? '' : 's'}, ${chips(totalLoss)}bb given up`}
      </div>
    {/if}
  </header>

  <div class="timeline">
    {#each reviewed as street, k}
      <div class="street">
        <div class="street-head">
          <span class="name">{street.name}</span>
          {#each street.board as c}<span class="mini" style:color={card(c).color}>{card(c).text}</span>{/each}
          <span class="muted">pot {chips(street.states[0].pot)}</span>
        </div>
        <div class="moves">
          {#each steps as s, i}
            {#if s.street === k}
              <button
                class="move {s.report?.grade ?? ''}"
                class:hero={s.actor === m.hero}
                class:current={i === current}
                onclick={() => (current = i)}
              >
                {m.seats[s.actor]}
                {moveText(s.move, s.before)}
                {#if s.report?.grade}<span class="dot" title={GRADE_TEXT[s.report.grade]}></span>{/if}
              </button>
            {/if}
          {/each}
          {#if statuses[k].state === 'solving'}
            <span class="muted small">
              Solving…{statuses[k].progress ? ` ${statuses[k].progress!.exploitability.toFixed(2)}%` : ''}
            </span>
          {:else if statuses[k].state === 'waiting'}
            <span class="muted small">Solved after the {reviewed[k - 1]?.name.toLowerCase() ?? 'flop'}</span>
          {/if}
        </div>
      </div>
    {/each}
  </div>

  {#each statuses as status, k}
    {#if status.state === 'error' && status.error}
      <div class="error-box">
        The {reviewed[k].name.toLowerCase()} could not be reviewed: {status.error}
      </div>
    {/if}
  {/each}

  {#if solvingStreet >= 0 && !step}
    {@const p = statuses[solvingStreet].progress}
    <div class="solving">
      <h2>Solving the {reviewed[solvingStreet].name.toLowerCase()}…</h2>
      {#if p}
        <p>
          <strong>{p.exploitability.toFixed(2)}%</strong>
          <span class="muted">exploitability (target {target}%) · {p.iterations} iterations</span>
        </p>
        <div class="meter"><div style:width="{meter(p)}%"></div></div>
      {:else}
        <p class="muted">Setting up…</p>
      {/if}
      {#if solvingStreet === 0}
        <p class="muted small">
          The flop takes longest: every turn and river below it is solved too. Later streets take seconds.
        </p>
      {/if}
      <button onclick={() => engine.stop()}>Stop here and use the solve so far</button>
    </div>
  {/if}

  {#if step}
    <div class="nav">
      <button disabled={current === 0} onclick={() => (current -= 1)}>← Previous</button>
      <span class="muted small">Decision {current + 1} of {steps.length}{solvingStreet >= 0 ? '+' : ''} · arrow keys move</span>
      <button disabled={current >= steps.length - 1} onclick={() => (current += 1)}>Next →</button>
    </div>

    {#if step.report}
      {@const r = step.report}
      {@const colors = actionColors(r.actions)}
      <div class="feedback {r.grade}">
        <div class="verdict">
          <span class="grade">{GRADE_TEXT[r.grade!]}</span>
          <span>
            You {moveText(step.move, step.before)}.
            {#if (r.loss ?? 0) > 0.005}
              That gives up {chips(r.loss!)}bb ({r.loss_pct!.toFixed(1)}% of the pot) against the best play.
            {:else}
              No EV lost.
            {/if}
          </span>
        </div>
        <table>
          <thead><tr><th>Action</th><th>Solver with {heroClass}</th><th>EV (bb)</th></tr></thead>
          <tbody>
            {#each r.actions as action, i}
              <tr class:chosen={i === r.chosen}>
                <td><span class="swatch" style:background={colors[i]}></span>{action}</td>
                <td>
                  <div class="freq">
                    <div class="bar"><div style:width="{r.freqs[i] * 100}%" style:background={colors[i]}></div></div>
                    {percent(r.freqs[i], 0)}
                  </div>
                </td>
                <td class="ev">{chips(r.evs[i])}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if r.weight < 0.002}
          <p class="muted small">
            The solution {step.street === 0 ? `never has ${heroClass} here: it is outside ${m.seats[m.hero]}'s preset
            range` : `almost never reaches this point with ${heroClass}`}. The review keeps your hand in at a token
            weight, so the EVs show what each action is worth with it, but the frequencies mean little; the grade uses
            EV.
          </p>
        {:else if r.reached < 0.02}
          <p class="muted small">
            The solver almost never has your hand here ({percent(r.reached)} of the time), so its frequencies for it
            mean little; the grade uses EV.
          </p>
        {/if}
        <p class="muted small">
          EV counts the pot at the start of the {reviewed[step.street].name.toLowerCase()} as no one's yet: folding is
          worth minus what you have bet on this street.
        </p>
      </div>
    {:else}
      <p class="villain">
        <strong>{m.seats[step.actor]}</strong>
        {moveText(step.move, step.before)}. Below: how their whole range plays here, and how often each hand takes
        the line they chose.
      </p>
    {/if}

    {#key current}
      <StrategyView
        view={step.view}
        line={[]}
        navigate={() => {}}
        explore={false}
        {names}
        taken={step.label}
        mark={step.actor === m.hero ? heroClass : null}
      />
    {/key}
  {/if}
</div>

<style>
  .hand {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 8px;
    margin-bottom: 12px;
    font-size: 16px;
  }
  .mini {
    background: #10151f;
    border: 1px solid #39465e;
    border-radius: 4px;
    padding: 1px 5px;
    font-weight: 700;
    margin-left: 3px;
  }
  .timeline {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-bottom: 14px;
  }
  .street-head {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-bottom: 4px;
  }
  .street-head .name {
    font-weight: 700;
    width: 46px;
  }
  .street-head .muted {
    margin-left: 8px;
  }
  .moves {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px;
    padding-left: 50px;
  }
  .move {
    font-size: 13px;
    padding: 3px 8px;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .move.hero {
    background: #1f2840;
  }
  .move.current {
    border-color: var(--accent);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: currentColor;
  }
  .move.best .dot {
    color: #2fbf71;
  }
  .move.correct .dot {
    color: #3aa7a0;
  }
  .move.inaccuracy .dot {
    color: #e3c34a;
  }
  .move.mistake .dot {
    color: #f08a3c;
  }
  .move.blunder .dot {
    color: #e5484d;
  }
  .nav {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 12px;
  }
  .solving {
    padding: 12px 0;
  }
  .solving h2 {
    margin: 0 0 8px;
    font-size: 20px;
  }
  .meter {
    height: 6px;
    background: var(--panel-2);
    border-radius: 3px;
    overflow: hidden;
    max-width: 420px;
    margin-bottom: 10px;
  }
  .meter div {
    height: 100%;
    background: var(--accent);
  }
  .feedback {
    background: var(--panel-2);
    border-radius: 8px;
    padding: 12px;
    margin-bottom: 16px;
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
    max-width: 560px;
    font-size: 14px;
  }
  th {
    text-align: left;
    color: var(--muted);
    font-weight: 500;
    padding: 4px 6px;
  }
  td {
    padding: 4px 6px;
  }
  tr.chosen td {
    background: #263150;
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
    gap: 6px;
  }
  .bar {
    width: 120px;
    height: 8px;
    background: #10151f;
    border-radius: 4px;
    overflow: hidden;
  }
  .bar div {
    height: 100%;
  }
  .ev {
    font-variant-numeric: tabular-nums;
  }
  .villain {
    margin: 0 0 12px;
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 13px;
  }
  .error-box {
    background: #3a1d22;
    border: 1px solid #6b2a33;
    border-radius: 6px;
    padding: 8px 12px;
    margin-bottom: 10px;
  }
</style>
