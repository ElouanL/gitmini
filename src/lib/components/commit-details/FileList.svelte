<script lang="ts">
  // List of files of a commit or two commits (03 "Right hand panel") : `commit-details-file-item` (`data-path`,
  // `data-change`), "... truncated list" beyond 2,000 files. One click opens the diff file in the central area.
  // Right click, Shift+F10 or the Menu key opens the file's menu (`commit-file`) when the parent names the commit the list belongs to.
  import { t, tp } from '$i18n/index';
  import { contextMenu } from '$lib/actions/context-menu';
  import { isTextInput } from '$lib/actions/shortcuts';
  import type { FileChange } from '$lib/ipc/types';
  import { EMPTY_SELECTION, moveFocus, type Selection } from '$lib/components/wt/selection';
  import { FALLBACK_VIEWPORT, LIST_ROW_HEIGHT } from '$lib/components/wt/virtual';

  let {
    files, truncated = false, onopen, selectedPath = null, menuOid = null,
  }: { files: FileChange[]; truncated?: boolean; onopen: (file: FileChange) => void; selectedPath?: string | null; menuOid?: string | null } = $props();

  const LETTER: Record<string, string> = { added: 'A', modified: 'M', deleted: 'D', renamed: 'R', copied: 'C', typechange: 'T', untracked: 'U' };

  let list = $state<HTMLUListElement>();
  let nav = $state<Selection>(EMPTY_SELECTION);
  let pointerDown = false;

  const paths = $derived(files.map((f) => f.path));
  const focusIndex = $derived(nav.focus === null ? -1 : paths.indexOf(nav.focus));
  const activeId = $derived(focusIndex >= 0 ? `commit-details-file-${focusIndex}` : undefined);

  // The list itself does not scroll: its nearest scrolling ancestor (the panel) does.
  function scrollParent(): HTMLElement | null {
    for (let el = list?.parentElement ?? null; el; el = el.parentElement) {
      const oy = getComputedStyle(el).overflowY;
      if (oy === 'auto' || oy === 'scroll') return el;
    }
    return null;
  }

  function reveal(index: number): void {
    const sp = scrollParent();
    if (index < 0 || !list || !sp) return;
    const top = list.getBoundingClientRect().top - sp.getBoundingClientRect().top + sp.scrollTop + index * LIST_ROW_HEIGHT;
    const h = sp.clientHeight || FALLBACK_VIEWPORT;
    if (top < sp.scrollTop) sp.scrollTop = top;
    else if (top + LIST_ROW_HEIGHT > sp.scrollTop + h) sp.scrollTop = top + LIST_ROW_HEIGHT - h;
  }

  function onkeydown(e: KeyboardEvent): void {
    if (e.defaultPrevented || e.isComposing || isTextInput(e.target) || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const page = Math.max(1, Math.floor((scrollParent()?.clientHeight || FALLBACK_VIEWPORT) / LIST_ROW_HEIGHT) - 1);
    let move: number | 'home' | 'end' | null = null;
    switch (e.key) {
      case 'ArrowDown': move = 1; break;
      case 'ArrowUp': move = -1; break;
      case 'PageDown': move = page; break;
      case 'PageUp': move = -page; break;
      case 'Home': move = 'home'; break;
      case 'End': move = 'end'; break;
    }
    if (move !== null) {
      e.preventDefault();
      nav = moveFocus(nav, paths, move);
      reveal(nav.focus === null ? -1 : paths.indexOf(nav.focus));
      return;
    }
    if (e.key === 'Enter' && focusIndex >= 0) {
      e.preventDefault();
      onopen(files[focusIndex]!);
    }
  }

  function onfocus(): void {
    // Arrival on the keyboard (Tab, Mod+3): the first file becomes the focused file.
    if (pointerDown || focusIndex >= 0 || files.length === 0) return;
    nav = { paths: new Set(), anchor: paths[0]!, focus: paths[0]! };
  }

  function dir(path: string): string {
    const i = path.lastIndexOf('/');
    return i < 0 ? '' : path.slice(0, i + 1);
  }
  function base(path: string): string {
    const i = path.lastIndexOf('/');
    return i < 0 ? path : path.slice(i + 1);
  }
</script>

<div class="files">
  <div class="count muted" data-testid="commit-details-file-count">{files.length === 0 ? t('graph.details.files.none') : tp('graph.details.files', files.length)}</div>
  <ul
    bind:this={list}
    data-testid="commit-details-file-list"
    role="listbox"
    tabindex={files.length > 0 ? 0 : -1}
    data-zone-focus
    data-roving-list="commit-details"
    aria-label={t('graph.details.files.other', { n: files.length })}
    aria-multiselectable="false"
    aria-activedescendant={activeId}
    onpointerdown={() => (pointerDown = true)}
    onpointerup={() => (pointerDown = false)}
    onpointercancel={() => (pointerDown = false)}
    {onkeydown}
    {onfocus}
  >
    {#each files as f, i (f.path + '\u0000' + (f.oldPath ?? ''))}
      <li role="presentation">
        <button
          type="button"
          class="file"
          class:selected={selectedPath === f.path}
          class:focused={focusIndex === i}
          id="commit-details-file-{i}"
          role="option"
          aria-selected={selectedPath === f.path}
          tabindex="-1"
          data-testid="commit-details-file-item"
          data-path={f.path}
          data-change={f.change}
          title={t('graph.details.openDiff', { path: f.path })}
          onclick={() => { nav = { paths: new Set(), anchor: f.path, focus: f.path }; onopen(f); }}
          use:contextMenu={() => (menuOid ? { menu: 'commit-file', oid: menuOid, file: f } : null)}
        >
          <span class="letter" data-change={f.change} title={t(`graph.change.${f.change}`)}>{LETTER[f.change] ?? '?'}</span>
          <span class="name truncate">
            <span class="dir">{dir(f.path)}</span><span class="base">{base(f.path)}</span>
            {#if f.oldPath}<span class="from muted"> ← {f.oldPath}</span>{/if}
          </span>
          <span class="stat">
            {#if f.binary}
              <span class="muted">{t('graph.details.binary')}</span>
            {:else if f.additions !== null || f.deletions !== null}
              <span class="add">+{f.additions ?? 0}</span> <span class="del">−{f.deletions ?? 0}</span>
            {/if}
          </span>
        </button>
      </li>
    {/each}
  </ul>
  {#if truncated}
    <div class="truncated muted" data-testid="commit-details-truncated">{t('graph.details.truncated')}</div>
  {/if}
</div>

<style>
  .files { display: flex; flex-direction: column; min-height: 0; }
  .count { padding: 6px 12px; font-size: 12px; }
  ul { margin: 0; padding: 0; list-style: none; }
  .file {
    display: grid; grid-template-columns: 18px minmax(0, 1fr) auto; align-items: center; gap: 8px; width: 100%; height: 28px; padding: 0 12px;
    border: 0; background: transparent; color: var(--fg); text-align: left; font-size: 12px;
  }
  .file:hover { background: var(--row-hover); }
  .file.selected { background: var(--row-selected); }
  ul:focus-visible { outline: none; }
  ul:focus-visible .file.focused { box-shadow: inset 0 0 0 2px var(--accent); }
  .file:focus-visible { box-shadow: inset 0 0 0 2px var(--accent); }
  .letter { display: inline-flex; align-items: center; justify-content: center; width: 16px; height: 16px; border-radius: 3px; font-size: 10px; font-weight: 700; color: var(--bg); background: var(--fg-muted); }
  .letter[data-change='added'], .letter[data-change='untracked'] { background: var(--success); }
  .letter[data-change='modified'], .letter[data-change='typechange'] { background: var(--warn); }
  .letter[data-change='deleted'] { background: var(--danger); }
  .letter[data-change='renamed'], .letter[data-change='copied'] { background: var(--info); }
  .dir { color: var(--fg-muted); }
  .stat { font-family: var(--font-mono); font-size: 11px; white-space: nowrap; }
  .add { color: var(--success); }
  .del { color: var(--danger); }
  .truncated { padding: 6px 12px 12px; font-size: 12px; }
</style>
