<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { graph } = captureStores();
  // Author filter (`graph-filter`): a popover anchored under the funnel of the AUTHOR column. The list holds the authors of the
  // loaded history (one per e-mail); typing narrows it; a click or Enter filters the graph on that author and closes the popover.
  // Nothing is hidden: the commits of the other authors stay in the list, dimmed. Escape or a press outside closes the popover
  // and KEEPS the filter; "Clear filter" drops it.
  import { onMount } from 'svelte';

  import { t } from '$i18n/index';
  import Icon from '../ui/Icon.svelte';
  import { applyRow, authorRows, authorsOf, type AuthorRow } from './model/author-filter';
  import { avatarColor, initials } from './model/format';

  let { anchor }: { anchor: HTMLElement | null } = $props();

  const WIDTH = 320;
  const MARGIN = 8;
  /** Gap between the funnel and the popover; also the room kept under the popover. */
  const GAP = 6;

  const uid = $props.id();
  const id = `gr-fp-${uid}`;
  let popover: HTMLDivElement;
  let input: HTMLInputElement;
  let listEl: HTMLDivElement;
  let text = $state('');
  /** The row the arrows are on, or -1 for "the first author". */
  let active = $state(-1);
  let left = $state(MARGIN);
  let top = $state(28);
  let width = $state(WIDTH);

  const rows = $derived(authorRows(authorsOf(graph.pages), text, graph.filter));
  const firstAuthor = $derived(rows.findIndex((r) => r.kind === 'author'));
  const current = $derived(active < 0 ? firstAuthor : Math.min(active, rows.length - 1));
  const clearRow = $derived(rows[0]?.kind === 'clear' ? rows[0] : null);
  const authorRowsOnly = $derived(rows.flatMap((r, i) => (r.kind === 'author' ? [{ r, i }] : [])));

  /** Under the funnel, centred on it, and pushed back inside the graph area when it would stick out on either side. */
  function place(): void {
    const root = popover?.parentElement;
    if (!root) return;
    const box = root.getBoundingClientRect();
    const a = anchor?.getBoundingClientRect();
    width = Math.max(0, Math.min(WIDTH, box.width - 2 * MARGIN));
    if (!a || (a.width === 0 && a.height === 0)) {
      // The column is hidden (narrow window): there is no funnel to hang from, the popover takes the right edge.
      left = Math.max(MARGIN, box.width - width - MARGIN);
      top = 28;
      return;
    }
    const centre = a.left + a.width / 2 - box.left;
    left = Math.round(Math.max(MARGIN, Math.min(centre - width / 2, box.width - width - MARGIN)));
    top = Math.round(a.bottom - box.top + GAP);
  }

  function choose(row: AuthorRow): void {
    if (row.kind === 'clear') graph.clearFilter();
    else graph.filter = applyRow(graph.filter, row);
    graph.closeFilter();
  }

  function move(by: number): void {
    if (rows.length === 0) return;
    active = current < 0 ? (by > 0 ? 0 : rows.length - 1) : (current + by + rows.length) % rows.length;
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.isComposing) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      move(e.key === 'ArrowDown' ? 1 : -1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const row = rows[current];
      if (row) choose(row);
    }
  }

  // The highlighted row stays visible while the arrows walk a long list.
  $effect(() => {
    void current;
    listEl?.querySelector('[data-active="true"]')?.scrollIntoView?.({ block: 'nearest' });
  });

  onMount(() => {
    let byPointer = false;
    place();
    input.focus();
    // A press outside closes the popover (the filter stays); the funnel that opens it toggles it itself.
    const away = (e: Event): void => {
      const target = e.target instanceof Element ? e.target : null;
      if (!target || popover.contains(target) || target.closest('[data-filter-opener]')) return;
      byPointer = true;
      graph.closeFilter();
    };
    document.addEventListener('pointerdown', away, true);
    window.addEventListener('resize', place);
    const watch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(place);
    if (popover.parentElement) watch?.observe(popover.parentElement);
    return () => {
      document.removeEventListener('pointerdown', away, true);
      window.removeEventListener('resize', place);
      watch?.disconnect();
      // Closed from the keyboard (or by a choice): the focus goes back to the funnel instead of falling on the page.
      const lost = document.activeElement === document.body || popover.contains(document.activeElement);
      if (byPointer || !lost) return;
      anchor?.focus({ preventScroll: true });
      if (document.activeElement === anchor) return;
      document.querySelector<HTMLElement>('[data-testid="graph-viewport"]')?.focus({ preventScroll: true });
    };
  });
</script>

<div
  class="pop" bind:this={popover} data-testid="graph-filter" role="dialog" aria-label={t('graph.filter.label')}
  style:left="{left}px" style:top="{top}px" style:width="{width}px" style:max-height="calc(100% - {top + GAP}px)"
>
  <div class="pop-top">
    <span class="pop-mag"><Icon name="search" size={16} /></span>
    <input
      bind:this={input}
      bind:value={text}
      oninput={() => (active = -1)}
      onkeydown={onKeydown}
      class="pop-input"
      type="text"
      role="combobox"
      aria-expanded="true"
      aria-controls="{id}-list"
      aria-autocomplete="list"
      aria-activedescendant={current >= 0 ? `${id}-opt-${current}` : undefined}
      aria-label={t('graph.filter.label')}
      placeholder={t('graph.filter.placeholder')}
      data-testid="graph-filter-input"
      spellcheck="false"
      autocomplete="off"
    />
  </div>

  <div class="pop-list" id="{id}-list" role="listbox" aria-label={t('graph.filter.listLabel')} bind:this={listEl} data-testid="graph-filter-list">
    {#if clearRow}
      <!-- Mouse: the input keeps the focus (mousedown is not taken); keyboard: arrows and Enter in the input. -->
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <div
        id="{id}-opt-0" class="opt" role="option" tabindex="-1" aria-selected={current === 0} data-testid="graph-filter-option" data-kind="clear"
        data-active={current === 0}
        onmousedown={(e) => e.preventDefault()} onmousemove={() => { if (active !== 0) active = 0; }} onclick={() => choose(clearRow)}
      >
        <span class="ico"><Icon name="x" size={14} /></span>
        <span class="opt-main"><span class="opt-name">{t('graph.filter.clear')}</span></span>
      </div>
    {/if}
    <div role="group" aria-labelledby="{id}-h">
      <div class="pop-h" id="{id}-h">{t('graph.filter.section.authors')}</div>
      {#each authorRowsOnly as { r, i } (r.id)}
        {#if r.kind === 'author'}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <div
            id="{id}-opt-{i}" class="opt" role="option" tabindex="-1" aria-selected={r.current} data-testid="graph-filter-option" data-kind="author" data-value={r.value}
            data-active={i === current} data-current={r.current ? 'true' : undefined}
            onmousedown={(e) => e.preventDefault()} onmousemove={() => { if (active !== i) active = i; }} onclick={() => choose(r)}
          >
            <span class="av" data-color={avatarColor(r.value)} aria-hidden="true">{initials(r.name || r.value)}</span>
            <span class="opt-main">
              <span class="opt-name">{r.name || r.value}</span>
              {#if r.name && r.value !== r.name}<span class="opt-sub">{r.value}</span>{/if}
            </span>
            {#if r.current}<span class="opt-end"><Icon name="check" size={14} /></span>{/if}
          </div>
        {/if}
      {/each}
      {#if authorRowsOnly.length === 0}
        <div class="pop-empty muted" data-testid="graph-filter-empty">{text.trim() === '' ? t('graph.filter.noAuthors') : t('graph.filter.noMatch')}</div>
      {/if}
    </div>
  </div>
</div>

<style>
  /* Hangs from the funnel of the AUTHOR column and floats over the rows: no space is taken from the graph. Theme variables only. */
  .pop {
    position: absolute; z-index: var(--z-banner, 20);
    display: flex; flex-direction: column;
    border: 1px solid var(--border); border-radius: 12px; overflow: hidden;
    background: var(--bg-elev);
    background: color-mix(in srgb, var(--bg-elev) 88%, transparent);
    -webkit-backdrop-filter: blur(16px) saturate(1.15); backdrop-filter: blur(16px) saturate(1.15);
    box-shadow: var(--shadow-dialog);
    animation: pop-in 130ms cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  @keyframes pop-in {
    from { opacity: 0; transform: translateY(-6px) scale(0.985); }
    to { opacity: 1; transform: none; }
  }
  @media (prefers-reduced-motion: reduce) {
    .pop { animation: none; }
  }

  .pop-top { display: flex; align-items: center; gap: 8px; padding: 10px 12px; border-bottom: 1px solid var(--border); }
  .pop-mag { display: inline-flex; flex: none; color: var(--fg-muted); }
  .pop-input {
    flex: 1; min-width: 0; height: 24px; padding: 0; border: 0; outline: none; background: transparent; color: var(--fg);
    font: inherit; font-size: 14px; box-shadow: none;
  }
  .pop-input::placeholder { color: var(--fg-muted); }

  .pop-list { flex: 0 1 auto; min-height: 0; max-height: 320px; padding: 4px 6px 6px; overflow-y: auto; overscroll-behavior: contain; }
  .pop-h { padding: 8px 8px 4px; font-size: 11px; font-weight: 600; letter-spacing: 0.04em; text-transform: uppercase; color: var(--fg-muted); }
  .pop-empty { padding: 10px 8px 12px; font-size: 13px; }
  .opt { display: flex; align-items: center; gap: 10px; min-height: 36px; padding: 4px 8px; border-radius: 8px; cursor: pointer; }
  .opt[data-active='true'] { background: var(--row-hover); }
  .opt[data-current='true'] .opt-name { color: var(--accent); }
  .opt-main { display: flex; flex: 1; flex-direction: column; min-width: 0; line-height: 1.25; }
  .opt-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 13px; }
  .opt-sub { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11px; color: var(--fg-muted); }
  .opt-end { display: inline-flex; flex: none; align-items: center; color: var(--accent); }
  .ico { display: inline-flex; flex: none; align-items: center; justify-content: center; width: 26px; color: var(--fg-muted); }
  /* Same tablet as the AUTHOR column: initials on a lane colour derived from the e-mail (`data-color` sets `--c`). */
  .av {
    display: inline-flex; flex: none; align-items: center; justify-content: center; width: 26px; height: 26px; border-radius: 50%;
    background: var(--c, var(--lane-7)); color: var(--bg); font-size: 10px; font-weight: 700; line-height: 1;
  }
</style>
