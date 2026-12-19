// Graph filter: the criteria sent to `log_page` (`LogFilter`). Nothing is hidden by a filter: the rows that do not
// satisfy it stay in the list and are dimmed. Pure: no store, no DOM.
import type { LogFilter } from '$lib/ipc/types';

const KEYS = ['author', 'committer', 'message', 'sha', 'reference', 'since', 'until', 'merges'] as const;

/** Same criteria (the page is not fetched again for an unchanged filter). */
export function sameFilter(a: LogFilter | null, b: LogFilter | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return KEYS.every((k) => (a[k] ?? null) === (b[k] ?? null));
}
