<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { graph } = captureStores();
  // Search box (GRAPH-03), like GitKraken's: a small box floating at the top right of the graph, over the column titles, that
  // takes no row from the list. Magnifier, field (150 ms debounce), counter "3 of 42", previous / next, close. The results
  // stay in full in the graph and the other rows fade (controller `onMatches`), so the box itself has no list to show.
  // `Enter` = next, `Shift+Enter` = previous; `Escape` closes (global dispatcher) and keeps the selection.
  import { onMount } from 'svelte';

  import { t } from '$i18n/index';
  import Icon from '../ui/Icon.svelte';
  import type { GraphController } from './controller.svelte';
  import { totalLabel } from './model/search.svelte';

  let { ctrl }: { ctrl: GraphController } = $props();
  const search = $derived(ctrl.search);
  let input: HTMLInputElement;

  /** "3 of 42" while there are results, "No results" once the search came back empty, nothing while it is still out. */
  const status = $derived.by(() => {
    if (search.matches.length > 0) return t('graph.search.count', { n: search.index + 1, total: totalLabel(search.matches.length, search.truncated) });
    return search.empty ? t('graph.search.none') : '';
  });

  onMount(() => {
    input.focus();
    input.select();
    return () => {
      // Closing: ignored flight queries, highlighted removed, focus returned to the graph; current selection is kept.
      if (!graph.searchOpen) graph.searchQuery = '';
      search.close();
      ctrl.els?.viewport.focus({ preventScroll: true });
    };
  });

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'Enter') {
      e.preventDefault();
      if (e.shiftKey) search.prev();
      else search.next();
    }
  }
</script>

<div class="gr-search" data-testid="graph-search" role="search">
  <span class="gr-search-icon" aria-hidden="true"><Icon name="search" size={15} /></span>
  <input
    bind:this={input}
    class="gr-search-input"
    type="search"
    data-testid="graph-search-input"
    data-empty-result={search.empty ? 'true' : undefined}
    aria-label={t('graph.search.label')}
    placeholder={t('graph.search.placeholder')}
    value={search.query}
    oninput={(e) => { graph.searchQuery = e.currentTarget.value; search.input(e.currentTarget.value); }}
    onkeydown={onKeydown}
    spellcheck="false"
    autocomplete="off"
  />
  <span class="gr-search-count" data-testid="graph-search-count" data-none={search.empty ? 'true' : undefined} aria-live="polite">{status}</span>
  <button type="button" class="gr-search-btn" data-testid="graph-search-prev-btn" title={t('graph.search.prev')} aria-label={t('graph.search.prev')} disabled={search.matches.length === 0} onclick={() => search.prev()}>
    <Icon name="arrow-up" size={14} />
  </button>
  <button type="button" class="gr-search-btn" data-testid="graph-search-next-btn" title={t('graph.search.next')} aria-label={t('graph.search.next')} disabled={search.matches.length === 0} onclick={() => search.next()}>
    <Icon name="arrow-down" size={14} />
  </button>
  <button type="button" class="gr-search-btn" data-testid="graph-search-close-btn" title={t('graph.search.close')} aria-label={t('graph.search.close')} onclick={() => (graph.searchOpen = false)}>
    <Icon name="x" size={14} />
  </button>
</div>
