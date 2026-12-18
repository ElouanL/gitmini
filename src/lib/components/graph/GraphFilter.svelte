<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { graph } = captureStores();
  // Filter bar (`graph-filter`): criteria on the commits of the history. Nothing is hidden: the commits that do not match
  // every criterion stay in the list, dimmed. Text fields apply after a short calm, dates and the merge choice at once.
  // Closing the bar (`graph.closeFilter()`) drops the filter; switching tabs does not: the bar comes back with what was applied.
  import { onMount } from 'svelte';

  import { t, tp } from '$i18n/index';
  import { createDebouncer } from '$lib/stores/schedule';
  import Icon from '../ui/Icon.svelte';
  import { criteriaCount, toDraft, toFilter, type FilterDraft } from './model/filter';

  const FILTER_DEBOUNCE_MS = 250;

  let draft = $state<FilterDraft>(toDraft(graph.filter));
  let first: HTMLInputElement;
  const count = $derived(criteriaCount(graph.filter));

  const apply = (): void => {
    graph.filter = toFilter(draft);
  };
  const later = createDebouncer(apply, FILTER_DEBOUNCE_MS);
  const now = (): void => {
    later.cancel();
    apply();
  };
  const clear = (): void => {
    later.cancel();
    draft = toDraft(null);
    graph.filter = null;
    first?.focus();
  };

  onMount(() => {
    first.focus();
    first.select();
    return () => later.cancel();
  });
</script>

<div class="gr-filter" data-testid="graph-filter" role="group" aria-label={t('graph.filter.label')}>
  <label class="gr-fl">
    <span>{t('graph.filter.author')}</span>
    <input bind:this={first} class="input" type="search" data-testid="graph-filter-author" placeholder={t('graph.filter.authorHint')} bind:value={draft.author} oninput={() => later.call()} spellcheck="false" autocomplete="off" />
  </label>
  <label class="gr-fl">
    <span>{t('graph.filter.committer')}</span>
    <input class="input" type="search" data-testid="graph-filter-committer" bind:value={draft.committer} oninput={() => later.call()} spellcheck="false" autocomplete="off" />
  </label>
  <label class="gr-fl gr-fl-wide">
    <span>{t('graph.filter.message')}</span>
    <input class="input" type="search" data-testid="graph-filter-message" placeholder={t('graph.filter.messageHint')} bind:value={draft.message} oninput={() => later.call()} spellcheck="false" autocomplete="off" />
  </label>
  <label class="gr-fl">
    <span>{t('graph.filter.reference')}</span>
    <input class="input" type="search" data-testid="graph-filter-reference" placeholder={t('graph.filter.referenceHint')} bind:value={draft.reference} oninput={() => later.call()} spellcheck="false" autocomplete="off" />
  </label>
  <label class="gr-fl gr-fl-short">
    <span>{t('graph.filter.sha')}</span>
    <input class="input mono" type="search" data-testid="graph-filter-sha" bind:value={draft.sha} oninput={() => later.call()} spellcheck="false" autocomplete="off" />
  </label>
  <label class="gr-fl">
    <span>{t('graph.filter.since')}</span>
    <input class="input" type="date" data-testid="graph-filter-since" bind:value={draft.since} onchange={now} />
  </label>
  <label class="gr-fl">
    <span>{t('graph.filter.until')}</span>
    <input class="input" type="date" data-testid="graph-filter-until" bind:value={draft.until} onchange={now} />
  </label>
  <label class="gr-fl">
    <span>{t('graph.filter.merges')}</span>
    <select class="select" data-testid="graph-filter-merges" bind:value={draft.merges} onchange={now}>
      <option value="">{t('graph.filter.merges.all')}</option>
      <option value="only">{t('graph.filter.merges.only')}</option>
      <option value="exclude">{t('graph.filter.merges.exclude')}</option>
    </select>
  </label>
  <div class="gr-fl-end">
    <span class="gr-filter-status muted" data-testid="graph-filter-status" aria-live="polite">{count === 0 ? t('graph.filter.none') : tp('graph.filter.active', count)}</span>
    <button type="button" class="btn" data-testid="graph-filter-clear-btn" disabled={count === 0 && toFilter(draft) === null} onclick={clear}>{t('graph.filter.clear')}</button>
    <button type="button" class="icon-btn" data-testid="graph-filter-close-btn" title={t('graph.filter.close')} aria-label={t('graph.filter.close')} onclick={() => graph.closeFilter()}>
      <Icon name="x" size={14} />
    </button>
  </div>
</div>
