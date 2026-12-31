// Graph view interactions: click, `Mod`+click, `Shift`+click, keyboard, right click, double click on a label.
// The selection logic is PURE (model/selection.ts); this file translates DOM events and applies the result to the
// store.
import { checkoutTarget } from '$lib/actions/checkout';
import { focusZone } from '$lib/actions/focus';
import { isMac } from '$lib/actions/shortcuts';
import { reportError } from '$lib/errors/report';
import { openContextMenu } from '$lib/menus/registry';
import type { MenuTarget } from '$lib/menus/types';
import type { BranchInfo, RemoteBranchInfo, StashEntry, TagInfo } from '$lib/ipc/types';
import { graph, type Selection } from '$lib/stores/graph.svelte';
import { op } from '$lib/stores/op.svelte';
import { refs } from '$lib/stores/refs.svelte';
import { repo as tabs } from '$lib/stores/repo.svelte';
import type { GraphController } from './controller.svelte';
import { ROW_H } from './model/geometry';
import { NAV_KEYS, navTarget, navigate, pick, type NavKey, type Picked, type RowInfo } from './model/selection';

const LABEL_SELECTOR = '[data-testid="graph-ref-label"]';
/** Farthest the keyboard context menu opens from the left edge of the viewport (px). */
const MENU_MAX_OFFSET_X = 280;
/** Space kept between the keyboard context menu and the bottom edge of the viewport (px). */
const MENU_BOTTOM_MARGIN = 8;

interface Hit {
  index: number;
  kind: string;
}

/** Pool row under the event target. */
function rowFromEvent(e: Event): Hit | null {
  const el = (e.target as Element | null)?.closest?.('.gr-row') ?? null;
  if (!el || (el as HTMLElement).hidden) return null;
  const index = Number(el.getAttribute('data-index'));
  return Number.isFinite(index) ? { index, kind: el.getAttribute('data-kind') ?? '' } : null;
}

function apply(ctrl: GraphController, p: Picked): void {
  graph.setSelection(p.selection);
  ctrl.anchorRow = p.anchorRow;
  ctrl.cursorRow = p.cursorRow;
  if (p.selection.kind === 'commits') {
    for (const oid of p.selection.oids) {
      const r = ctrl.rowOf(oid);
      if (r >= 0) graph.noteRow(oid, r);
    }
  }
}

/** Click on a row: selects it (`Mod` toggles, `Shift` extends the range); another worktree's WIP row opens it. */
export function handleClick(ctrl: GraphController, e: MouseEvent): void {
  if (e.button !== 0) return;
  const hit = rowFromEvent(e);
  if (!hit) return;
  const info = ctrl.rowInfo(hit.index);
  ctrl.els?.viewport.focus({ preventScroll: true });
  if (!info) return; // skeleton line (page not yet loaded)
  // Another worktree's WIP line is not part of this log: it takes you to that worktree.
  if (info.kind === 'worktree-wip') {
    if (info.path) void tabs.open(info.path);
    return;
  }
  const mac = isMac();
  const mods = { mod: mac ? e.metaKey : e.ctrlKey, shift: e.shiftKey };
  apply(ctrl, pick(graph.selection, info, mods, { anchorRow: ctrl.anchorRow, getRow: (i) => ctrl.rowInfo(i) }));
}

export function handlePointerMove(ctrl: GraphController, e: PointerEvent): void {
  const hit = rowFromEvent(e);
  ctrl.setHover(hit ? hit.index : null);
}

// ── Clic droit

function branchOf(fullRef: string, oid: string): BranchInfo {
  return (
    refs.snapshot?.local.find((b) => b.fullRef === fullRef) ?? {
      name: fullRef.slice('refs/heads/'.length),
      fullRef,
      oid,
      isHead: false,
      upstream: null,
      tipDate: 0,
    }
  );
}

function remoteBranchOf(fullRef: string, oid: string): RemoteBranchInfo {
  const found = refs.snapshot?.remote.find((b) => b.fullRef === fullRef);
  if (found) return found;
  const rest = fullRef.slice('refs/remotes/'.length);
  const i = rest.indexOf('/');
  return { remote: i < 0 ? rest : rest.slice(0, i), name: i < 0 ? '' : rest.slice(i + 1), fullRef, oid };
}

function tagOf(fullRef: string, oid: string): TagInfo {
  const found = refs.snapshot?.tags.find((x) => x.fullRef === fullRef);
  return found ?? { name: fullRef.slice('refs/tags/'.length), fullRef, oid, targetOid: oid, annotated: false };
}

function stashOf(ctrl: GraphController, index: number): StashEntry | null {
  const r = ctrl.rowData(index);
  if (!r || r.kind !== 'stash') return null;
  return (
    refs.stashes.find((s) => s.index === r.stashIndex && s.oid === r.oid) ??
    refs.stashes.find((s) => s.oid === r.oid) ?? {
      index: r.stashIndex ?? 0,
      oid: r.oid,
      message: r.summary,
      branch: null,
      baseOid: r.parents[0] ?? '',
      hasIndex: false,
      hasUntracked: false,
      time: r.time,
    }
  );
}

/** Menu of this worktree's WIP row; selecting the row first when it is not selected yet. */
function wipMenuTarget(ctrl: GraphController): MenuTarget {
  if (graph.selection.kind !== 'wip') apply(ctrl, { selection: { kind: 'wip' }, anchorRow: -1, cursorRow: -1 });
  return { menu: 'wip' };
}

function stashMenuTarget(ctrl: GraphController, info: RowInfo, index: number): MenuTarget | null {
  const stash = stashOf(ctrl, index);
  if (!stash) return null;
  const sel = graph.selection;
  if (!(sel.kind === 'stash' && sel.oid === info.oid)) {
    const selection: Selection = { kind: 'stash', oid: info.oid, index: info.stashIndex ?? 0 };
    apply(ctrl, { selection, anchorRow: index, cursorRow: index });
  }
  return { menu: 'stash', stash };
}

/** Menu of a commit row: a row outside the selection replaces it, a row inside keeps the whole selection. */
function commitMenuTarget(ctrl: GraphController, info: RowInfo, index: number): MenuTarget {
  if (!graph.isSelected(info.oid) || graph.selection.kind !== 'commits') {
    const selection: Selection = { kind: 'commits', oids: [info.oid], anchor: info.oid };
    apply(ctrl, { selection, anchorRow: index, cursorRow: index });
  }
  return { menu: 'commit', oid: info.oid, oids: graph.selectedOids };
}

/** Target of a row's contextual menu; applies the rule "an out-of-selection row replaces it". */
function menuTargetForRow(ctrl: GraphController, index: number): MenuTarget | null {
  const info = ctrl.rowInfo(index);
  if (!info) return null;
  if (info.kind === 'worktree-wip') {
    const worktree = refs.worktrees.find((w) => w.path === info.path);
    return worktree ? { menu: 'worktree', worktree } : null;
  }
  if (info.kind === 'wip') return wipMenuTarget(ctrl);
  if (info.kind === 'stash') return stashMenuTarget(ctrl, info, index);
  return commitMenuTarget(ctrl, info, index);
}

function menuTargetForLabel(label: Element): MenuTarget | null {
  const ref = label.getAttribute('data-ref') ?? '';
  const kind = label.getAttribute('data-ref-kind');
  const row = label.closest('.gr-row')?.getAttribute('data-oid') ?? '';
  if (kind === 'local') return { menu: 'branch', branch: branchOf(ref, row) };
  if (kind === 'remote') return { menu: 'remote-branch', branch: remoteBranchOf(ref, row) };
  if (kind === 'tag') return { menu: 'tag', tag: tagOf(ref, row) };
  return null;
}

export function handleContextMenu(ctrl: GraphController, e: MouseEvent): void {
  const label = (e.target as Element | null)?.closest?.(LABEL_SELECTOR) ?? null;
  let target: MenuTarget | null = null;
  if (label) target = menuTargetForLabel(label);
  if (!target) {
    const hit = rowFromEvent(e);
    if (hit) target = menuTargetForRow(ctrl, hit.index);
  }
  if (!target) return;
  e.preventDefault();
  openContextMenu(target, e.clientX, e.clientY, null);
}

/** Double click on a label: checks the branch out (a remote branch gets a local branch, the current one is kept). */
export function handleDblClick(e: MouseEvent): void {
  const label = (e.target as Element | null)?.closest?.(LABEL_SELECTOR) ?? null;
  if (!label || op.busy) return;
  const ref = label.getAttribute('data-ref') ?? '';
  const kind = label.getAttribute('data-ref-kind');
  if (kind === 'remote') {
    void checkoutTarget({ kind: 'remote', ref: ref.slice('refs/remotes/'.length) });
    return;
  }
  if (kind !== 'local') return;
  const name = ref.slice('refs/heads/'.length);
  if (refs.snapshot?.local.find((b) => b.name === name)?.isHead) return;
  void checkoutTarget({ kind: 'local', name });
}

// ── Labels that do not fit: the "+n" badge opens the whole list over the line, stacked under the first label.

const STACK_OPEN_DELAY = 150;
const STACK_CLOSE_DELAY = 100;
let stackTimer: ReturnType<typeof setTimeout> | null = null;

function cancelStackTimer(): void {
  if (stackTimer !== null) clearTimeout(stackTimer);
  stackTimer = null;
}

function stackLater(fn: () => void, delay: number): void {
  if (stackTimer !== null) clearTimeout(stackTimer);
  stackTimer = setTimeout(() => {
    stackTimer = null;
    fn();
  }, delay);
}

function openRefStack(ctrl: GraphController, chip: Element): void {
  const stack = ctrl.refStack;
  const stage = ctrl.els?.stage;
  const row = chip.closest('.gr-row');
  const cell = row?.querySelector('.gr-c-refs');
  if (!stack || !stage || !row || !cell) return;
  const info = ctrl.labelsFor(Number(row.getAttribute('data-index')));
  if (!info || info.layout.hidden === 0) return;
  const s = stage.getBoundingClientRect();
  const r = row.getBoundingClientRect();
  const c = cell.getBoundingClientRect();
  stack.open(info.layout.all, info.color, { top: r.top - s.top, left: c.left - s.left });
}

/** Pointer over the stage: on a "+n" badge (opens after a pause), on the list (keeps it), elsewhere (closes it). */
export function handleRefStackOver(ctrl: GraphController, e: PointerEvent): void {
  const stack = ctrl.refStack;
  if (!stack) return;
  const target = e.target as Element | null;
  if (target?.closest?.('.gr-ref-stack')) {
    cancelStackTimer();
    return;
  }
  const chip = target?.closest?.('.gr-overflow') ?? null;
  if (chip) stackLater(() => openRefStack(ctrl, chip), STACK_OPEN_DELAY);
  else if (stack.isOpen) closeRefStackSoon(ctrl);
  else cancelStackTimer();
}

export function closeRefStackSoon(ctrl: GraphController): void {
  if (ctrl.refStack?.isOpen) stackLater(() => ctrl.refStack?.close(), STACK_CLOSE_DELAY);
  else cancelStackTimer();
}

// ── Clavier

let navChain: Promise<void> = Promise.resolve();

async function navigateKey(ctrl: GraphController, key: NavKey, shift: boolean): Promise<void> {
  let total = graph.total;
  if (key === 'End' && total === null) total = await ctrl.resolveTotal();
  const rowCount = total ?? ctrl.rowCount;
  const target = navTarget(key, ctrl.cursorRow, {
    rowCount, wip: ctrl.wipVisible, fallback: ctrl.visibleRange().first, step: ctrl.pageStep(),
  });
  if (target >= 0 && !ctrl.rowData(target)) {
    if (!(await ctrl.jumpToRow(target, 'nearest'))) return;
  }
  const info = ctrl.rowInfo(target);
  if (!info) return;
  apply(ctrl, navigate(graph.selection, info, shift, { anchorRow: ctrl.anchorRow, getRow: (i) => ctrl.rowInfo(i) }));
  // PageUp / PageDown turn the page (viewport scrolls from the same number of rows as the cursor), other keys do
  // the minimum scrolling that keeps the selected line visible.
  if (key === 'PageUp') ctrl.scrollByRows(-ctrl.pageStep());
  else if (key === 'PageDown') ctrl.scrollByRows(ctrl.pageStep());
  ctrl.scrollToRow(target, 'nearest');
}

const isMenuKey = (e: KeyboardEvent): boolean => (e.shiftKey && e.key === 'F10') || e.key === 'ContextMenu';

/** `Shift+F10` / the context-menu key: opens the menu of the cursor row, just below it. */
function openMenuAtCursor(ctrl: GraphController, e: KeyboardEvent): void {
  const row = ctrl.cursorRow ?? ctrl.visibleRange().first;
  const target = menuTargetForRow(ctrl, row);
  if (!target) return;
  e.preventDefault();
  e.stopPropagation();
  const vp = ctrl.els?.viewport;
  const r = vp?.getBoundingClientRect();
  const x = (r?.left ?? 0) + Math.min(MENU_MAX_OFFSET_X, (r?.width ?? 0) / 2);
  const y = (r?.top ?? 0) + Math.max(0, Math.min(ctrl.rowTop(row) + ROW_H, (r?.height ?? 0) - MENU_BOTTOM_MARGIN));
  openContextMenu(target, x, y, vp ?? null);
}

function queueNavigation(ctrl: GraphController, e: KeyboardEvent): void {
  e.preventDefault();
  const key = e.key as NavKey;
  const shift = e.shiftKey;
  // An unexpected exception is reported (never swallowed) and does not break the chain of the following keys.
  navChain = navChain.then(() => navigateKey(ctrl, key, shift)).catch((err: unknown) => void reportError(err));
}

/** A key pressed with no modifier: navigation, or `Enter` to move to the right panel. */
function handleBareKey(ctrl: GraphController, e: KeyboardEvent): void {
  if (NAV_KEYS.has(e.key)) {
    queueNavigation(ctrl, e);
    return;
  }
  if (e.key === 'Enter' && graph.selection.kind !== 'none') {
    e.preventDefault();
    focusZone('right');
  }
}

export function handleKeyDown(ctrl: GraphController, e: KeyboardEvent): void {
  if (e.defaultPrevented || e.isComposing) return;
  if (isMenuKey(e)) {
    openMenuAtCursor(ctrl, e);
    return;
  }
  if (e.key === 'Escape' && ctrl.refStack?.isOpen) {
    ctrl.refStack.close();
    e.preventDefault();
    return;
  }
  if (!(e.metaKey || e.ctrlKey || e.altKey)) handleBareKey(ctrl, e);
}
