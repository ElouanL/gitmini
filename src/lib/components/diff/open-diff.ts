// Opening of the diff viewer in the central zone (03 "Central Zone", 05 "diff Viewer").
// Contrat inter-domaines (voir src/README.md « Contrats inter-agents ») : n'importe quel composant peut faire
//   ui.openCenter('diff', { path, source })        // ou, plus court : openDiff(path, source)
// `source` is a `DiffSource` of (`unstaged`, `staged`, `commit`, `range`, `stash`, `conflict`).
import type { DiffSource } from '$lib/ipc/types';
import { activeSession, type Session } from '$lib/stores/session.svelte';
import { statusFor } from '$lib/stores/status.svelte';
import { ui, uiFor } from '$lib/stores/ui.svelte';
import { diffChangeGone } from './diff-state';

export interface DiffViewerProps {
  path: string;
  source: DiffSource;
}

export function openDiff(path: string, source: DiffSource): void {
  const props: DiffViewerProps = { path, source };
  ui.openCenter('diff', props as unknown as Record<string, unknown>);
}

/** Props of diff currently displayed in the central area, `null` if the graph is visible. */
export function currentDiff(): DiffViewerProps | null {
  const v = ui.centerView;
  if (v.id !== 'diff') return null;
  const p = v.props as Partial<DiffViewerProps>;
  return p.path && p.source ? { path: p.path, source: p.source } : null;
}

/**
 * After a commit (or a merge that ends): the central diff of a working-tree change that is no longer there is closed, so the
 * graph, with the new commit selected, shows again instead of a page that has nothing left to say. Only the tab that committed
 * is concerned; a diff of a commit, a range or a stash, another view and a file that still has changes stay.
 */
export function closeGoneDiff(owner: Session = activeSession.current): void {
  const tabUi = uiFor(owner);
  const v = tabUi.centerView;
  if (v.id !== 'diff') return;
  const p = v.props as Partial<DiffViewerProps>;
  if (!p.path || !p.source) return;
  const entry = statusFor(owner).files.find((f) => f.path === p.path);
  if (diffChangeGone(p.source, entry)) tabUi.closeCenter();
}
