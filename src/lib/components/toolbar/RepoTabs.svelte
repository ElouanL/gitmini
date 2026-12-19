<script lang="ts">
  import { tick } from 'svelte';
  import { runAction } from '$lib/actions/registry';
  import { repo } from '$lib/stores/repo.svelte';
  import { refsFor } from '$lib/stores/refs.svelte';
  import { headLabel, sameRepository } from '$lib/stores/worktree-tabs';
  import { opFor } from '$lib/stores/op.svelte';
  import { activeSession, type Session } from '$lib/stores/session.svelte';
  import { t } from '$i18n/index';
  import Icon from '../ui/Icon.svelte';
  import ProgressRing from '../ui/ProgressRing.svelte';
  import { overlayTitleBar } from '$lib/window-chrome';
  import MenuList, { type MenuListItem } from '../menu/MenuList.svelte';

  let root: HTMLElement;
  let strip: HTMLElement;
  let addButton: HTMLButtonElement;
  let listButton: HTMLButtonElement | undefined = $state();
  let menu = $state<'add' | 'list' | null>(null);
  let menuPosition = $state({ left: 8, top: 36 });
  let overflowing = $state(false);
  let fadeStart = $state(false);
  let fadeEnd = $state(false);
  const active = $derived(activeSession.current);
  // Worktrees of one repository each have a tab: those say which branch they are on, since the folder alone tells little.
  const worktreeBranch = (owner: Session): string | null =>
    repo.tabs.some((other) => sameRepository(owner.info, other.info))
      ? headLabel(refsFor(owner).head ?? owner.info?.head, (oid) => t('sidebar.worktree.detached', { oid }))
      : null;
  const items = $derived.by<MenuListItem[]>(() => [
    ...repo.recents.map((recent) => ({
      key: recent.path, label: recent.name, hint: recent.path, testid: 'repo-tabs-recent-item',
      disabled: repo.opening,
      onselect: () => { menu = null; void repo.open(recent.path); },
    })),
    { key: 'open', label: t('toolbar.openRepo'), testid: 'repo-tabs-open-btn', separatorBefore: repo.recents.length > 0,
      disabled: repo.opening, onselect: () => { menu = null; void runAction('repo.open'); } },
    { key: 'init', label: t('toolbar.initRepo'), testid: 'repo-tabs-init-btn',
      onselect: () => { menu = null; void runAction('repo.init'); } },
    { key: 'clone', label: t('toolbar.cloneRepo'), testid: 'repo-tabs-clone-btn',
      onselect: () => { menu = null; void runAction('repo.clone'); } },
  ]);
  const overlay = overlayTitleBar();
  const needsAttention = (owner: Session) => owner.attention || owner.missing;
  // Every open tab, reachable even when scrolled out of the strip.
  const tabItems = $derived.by<MenuListItem[]>(() => repo.tabs.map((owner) => ({
    key: String(owner.repoId), label: `${owner.info?.name ?? ''}${needsAttention(owner) ? ' •' : ''}`,
    hint: owner.info?.workdir, testid: 'repo-tabs-list-item', current: owner === active,
    onselect: () => { menu = null; void select(owner); },
  })));
  const hiddenAttention = $derived(overflowing && repo.tabs.some((owner) => owner !== active && needsAttention(owner)));

  $effect(() => {
    const id = active.repoId;
    void tick().then(() => root?.querySelector<HTMLElement>(`[data-repo-id="${id}"][role="tab"]`)
      ?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' }));
  });

  function measure(): void {
    if (!strip) return;
    const max = strip.scrollWidth - strip.clientWidth;
    overflowing = max > 1;
    fadeStart = strip.scrollLeft > 1;
    fadeEnd = strip.scrollLeft < max - 1;
  }

  $effect(() => {
    void repo.tabs;
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    observer?.observe(strip);
    void tick().then(measure);
    // A mouse wheel only reports deltaY; trackpads already scroll sideways natively.
    const wheel = (event: WheelEvent) => {
      if (!overflowing || event.deltaX !== 0 || event.ctrlKey) return;
      event.preventDefault();
      strip.scrollLeft += event.deltaY;
    };
    strip.addEventListener('wheel', wheel, { passive: false });
    return () => { observer?.disconnect(); strip.removeEventListener('wheel', wheel); };
  });

  async function select(owner: Session): Promise<void> {
    if (!repo.activate(owner)) return;
    await tick();
    root.querySelector<HTMLElement>(`[data-repo-id="${owner.repoId}"][role="tab"]`)?.focus({ preventScroll: true });
  }

  function onkey(event: KeyboardEvent): void {
    const target = event.target as HTMLElement;
    if (target.getAttribute('role') !== 'tab') return;
    const i = repo.tabs.indexOf(active);
    let next: number;
    if (event.key === 'ArrowRight') next = (i + 1) % repo.tabs.length;
    else if (event.key === 'ArrowLeft') next = (i - 1 + repo.tabs.length) % repo.tabs.length;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = repo.tabs.length - 1;
    else return;
    event.preventDefault();
    void select(repo.tabs[next]!);
  }

  function toggleMenu(kind: 'add' | 'list'): void {
    const rect = (kind === 'add' ? addButton : listButton!).getBoundingClientRect();
    // The list sits left of "+", so its panel hangs from the button's right edge.
    const left = kind === 'add' ? rect.left : rect.right - 320;
    menuPosition = { left: Math.max(8, Math.min(left, window.innerWidth - 328)), top: rect.bottom };
    menu = menu === kind ? null : kind;
  }

  async function close(owner: Session): Promise<void> {
    await repo.close(owner);
    await tick();
    root.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus({ preventScroll: true });
  }

  function closeMenu(refocus = true): void {
    const kind = menu;
    menu = null;
    if (refocus) (kind === 'list' ? listButton : addButton)?.focus();
  }
</script>

<svelte:window onpointerdown={(event) => {
  if (!(event.target as Element)?.closest('[data-repo-tabs-add], [data-repo-tabs-list]')) closeMenu(false);
}} onkeydown={(event) => {
  if (menu && event.key === 'Escape') { event.preventDefault(); closeMenu(); }
}} />

<header class="tabs-bar" class:overlay data-tauri-drag-region data-testid="repo-tabs" bind:this={root}>
  <div class="tabs" data-tauri-drag-region style:--count={repo.tabs.length} class:fade-start={fadeStart} class:fade-end={fadeEnd} role="tablist" tabindex="-1"
    aria-label={t('tabs.label')} bind:this={strip} onkeydown={onkey} onscroll={measure}>
    {#each repo.tabs as owner (owner)}
      {@const operation = opFor(owner).inflight}
      {@const branch = worktreeBranch(owner)}
      <div class="tab" class:active={owner === active} class:working={operation !== null} role="presentation">
        <button type="button" role="tab" class="go" id={`repo-tab-${owner.repoId}`}
          data-testid="repo-tab" data-repo-id={owner.repoId} data-path={owner.info?.workdir}
          aria-selected={owner === active} aria-controls="repo-panel" tabindex={owner === active ? 0 : -1}
          title={owner.info?.workdir} onclick={() => void select(owner)}>
          {#if owner.icon}
            <img class="mg picture" src={owner.icon} alt="" />
          {:else}
            <span class="mg" aria-hidden="true">{(owner.info?.name ?? '?').slice(0, 1).toUpperCase()}</span>
          {/if}
          <span class="name">{owner.info?.name}</span>
          {#if branch}<span class="wt-branch" data-testid="repo-tab-branch" title={branch}>{branch}</span>{/if}
        </button>
        <span class="tail">
          {#if operation}
            <span class="mark busy" data-testid="repo-tab-progress" title={operation.progressLabel ?? operation.label}>
              <ProgressRing percent={operation.percent} label={operation.progressLabel ?? operation.label} />
            </span>
          {:else if owner.attention || owner.missing}
            <span class="mark attention" data-testid="repo-tab-attention" aria-label={t('tabs.attention')}>•</span>
          {/if}
          <button type="button" class="close" data-testid="repo-tab-close-btn" data-repo-id={owner.repoId}
            disabled={operation !== null || repo.opening} aria-label={t('tabs.close', { name: owner.info?.name ?? '' })}
            title={repo.opening ? t('app.loading') : operation ? t('tabs.busy') : t('tabs.close', { name: owner.info?.name ?? '' })}
            onclick={() => void close(owner)}><Icon name="x" size={12} /></button>
        </span>
      </div>
    {/each}
  </div>
  {#if overflowing}
    <div class="list" data-repo-tabs-list>
      <button type="button" class="add-button" data-testid="repo-tabs-list-btn" bind:this={listButton}
        aria-label={t('tabs.list')} title={t('tabs.list')} aria-haspopup="menu" aria-expanded={menu === 'list'}
        onclick={() => toggleMenu('list')}>
        <Icon name="chevron-down" size={14} />
        {#if hiddenAttention}<span class="list-dot" data-testid="repo-tabs-list-attention" aria-hidden="true"></span>{/if}
      </button>
      {#if menu === 'list'}
        <div class="menu-panel" style:left="{menuPosition.left}px" style:top="{menuPosition.top}px">
          <MenuList items={tabItems} testid="repo-tabs-list-menu" label={t('tabs.list')} onclose={() => closeMenu()} />
        </div>
      {/if}
    </div>
  {/if}
  <div class="add" data-repo-tabs-add>
    <button type="button" class="add-button" data-testid="repo-tabs-add-btn" bind:this={addButton}
      aria-label={t('tabs.add')} title={t('tabs.add')} aria-haspopup="menu" aria-expanded={menu === 'add'}
      onclick={() => toggleMenu('add')}><Icon name="plus" size={17} /></button>
    {#if menu === 'add'}
      <div class="menu-panel" style:left="{menuPosition.left}px" style:top="{menuPosition.top}px">
        <MenuList {items} testid="repo-tabs-menu" label={t('tabs.add')} onclose={() => closeMenu()} />
      </div>
    {/if}
  </div>
</header>

<style>
  /* The strip is the toolbar's neighbour: a pill for the active tab, a monogram for each repository. */
  .tabs-bar { display: flex; flex: none; height: var(--size-tabs-bar); align-items: center; gap: 2px; padding: 0 8px 0 12px; background: var(--bg-elev); border-bottom: 1px solid var(--border); }
  /* No native scrollbar: it ate the bar's height and added a stray vertical one. Wheel, trackpad, focus and the list scroll it. */
  .tabs-bar.overlay { padding-left: var(--lights, 92px); }
  /* Room for every tab at its own width (176 px and the gap), so that nothing moves when the selection does; less when the bar is full. */
  /* The padding (taken back by the margin) is room for the ring and the shadow of the first and last tab, which the scrolling box would cut. */
  .tabs { box-sizing: content-box; padding: 0 3px; margin: 0 -3px; display: flex; flex: 0 1 calc(var(--count, 1) * 178px - 2px); align-items: center; gap: 2px; height: 100%; min-width: 0; overflow-x: auto; overflow-y: hidden; scrollbar-width: none; }
  .tabs::-webkit-scrollbar { display: none; }
  .tabs.fade-start { -webkit-mask-image: linear-gradient(to right, transparent, #000 24px); mask-image: linear-gradient(to right, transparent, #000 24px); }
  .tabs.fade-end { -webkit-mask-image: linear-gradient(to left, transparent, #000 24px); mask-image: linear-gradient(to left, transparent, #000 24px); }
  .tabs.fade-start.fade-end {
    -webkit-mask-image: linear-gradient(to right, transparent, #000 24px, #000 calc(100% - 24px), transparent);
    mask-image: linear-gradient(to right, transparent, #000 24px, #000 calc(100% - 24px), transparent);
  }
  /* Tabs shrink (name ellipsized) down to a floor before the strip starts scrolling. */
  .tab { position: relative; display: flex; flex: 0 1 176px; align-items: center; min-width: 112px; height: var(--size-tab); border-radius: var(--radius-md); color: var(--fg-soft); transition: background-color var(--duration-base), color var(--duration-base); }
  .tab.active { color: var(--fg); background: var(--bg-raised); box-shadow: var(--shadow-tab); }
  .tab:hover:not(.active) { background: var(--control-hover); color: var(--fg); }
  .go { display: flex; flex: 1; align-items: center; gap: 8px; min-width: 0; padding: 0 0 0 6px; height: 100%; background: transparent; color: inherit; border: 0; border-radius: inherit; cursor: pointer; }
  .mg { display: inline-flex; flex: none; align-items: center; justify-content: center; width: 20px; height: 20px; border-radius: var(--radius-sm); background: var(--neutral-hover); color: var(--fg-soft); font: 600 11px/1 var(--font-ui); }
  .tab.active .mg { background: var(--fg); color: var(--bg); }
  /* The picture of the project (its favicon or app icon) takes the place of the letter, on no ground of its own. */
  .mg.picture, .tab.active .mg.picture { object-fit: contain; background: transparent; -webkit-user-drag: none; }
  .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tab.active .name { font-weight: 600; }
  .close, .add-button { display: grid; place-items: center; flex: none; padding: 0; border: 0; background: transparent; color: var(--fg-muted); cursor: pointer; }
  /* The close button is part of the tab: it takes the place of the status mark, in the same 24px, on hover or focus. */
  .tail { position: relative; flex: none; width: 24px; height: 24px; margin-right: 4px; }
  .tail .mark, .tail .close { position: absolute; inset: 0; margin: auto; }
  .mark { display: grid; place-items: center; transition: opacity var(--duration-fast); }
  .close { width: 22px; height: 22px; border-radius: var(--radius-sm); opacity: 0; pointer-events: none; transition: opacity var(--duration-fast), background-color var(--duration-base), color var(--duration-base); }
  .tab:hover .close, .tab:focus-within .close { opacity: 1; pointer-events: auto; }
  .tab:hover .mark:not(.busy), .tab:has(.close:focus-visible) .mark:not(.busy) { opacity: 0; }
  /* While something runs the ring stays, and the close button (disabled then) stays out of sight. */
  .tab.working .close { opacity: 0; pointer-events: none; }
  .close:hover, .add-button:hover { background: var(--control-hover); color: var(--fg); }
  .tab:not(.working):hover .close:disabled, .tab:not(.working):focus-within .close:disabled { opacity: .35; }
  .close:disabled { cursor: default; }
  .wt-branch { min-width: 0; max-width: 130px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font: 11px var(--font-mono); color: var(--fg-muted); }
  .attention { color: var(--warn); font-size: 18px; }
  .add, .list { position: relative; flex: none; }
  .add-button { position: relative; width: var(--size-tab); height: var(--size-tab); border-radius: var(--radius-md); transition: background-color var(--duration-base), color var(--duration-base); }
  .list-dot { position: absolute; top: 5px; right: 5px; width: 7px; height: 7px; border-radius: 50%; background: var(--warn); }
  .menu-panel { position: fixed; z-index: var(--z-menu); width: 320px; max-height: min(480px, 75vh); overflow-y: auto; background: var(--bg-raised); border-radius: var(--radius-lg); box-shadow: var(--shadow-menu); animation: menu-in var(--duration-enter) var(--ease-out); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
</style>
