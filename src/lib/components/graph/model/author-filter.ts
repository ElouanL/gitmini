// Author filter popover: the authors of the loaded history it offers, how typed text narrows them, and how a choice
// sets the `author` criterion of the filter (`LogFilter`, see `filter.ts`; the other criteria are left as they are).
// Pure: no store, no DOM.
import type { LogFilter, LogPage } from '$lib/ipc/types';

export interface AuthorChoice {
  name: string;
  email: string;
}

/** The backend's author criterion has no notion of identity: an author is the e-mail (any case), else the name. */
const authorKey = (a: AuthorChoice): string => (a.email || a.name).trim().toLowerCase();

/** The authors of the loaded pages, once each, the one of the most recent commit first. */
export function authorsOf(pages: readonly LogPage[]): AuthorChoice[] {
  const seen = new Set<string>();
  const out: AuthorChoice[] = [];
  for (const page of [...pages].sort((a, b) => a.start - b.start)) {
    for (const r of page.rows) {
      const a = page.authors[r.author];
      if (!a) continue;
      const key = authorKey(a);
      if (key === '' || seen.has(key)) continue;
      seen.add(key);
      out.push({ name: a.name, email: a.email });
    }
  }
  return out;
}

/** One row of the popover: an author to filter on, or "Clear filter". */
export type AuthorRow =
  | { kind: 'clear'; id: 'clear' }
  | {
      kind: 'author';
      id: string;
      /** What goes into the criterion: the e-mail, or the name when there is none. */
      value: string;
      name: string;
      /** The criterion in force. */
      current: boolean;
    };

const has = (hay: string, needle: string): boolean => hay.toLowerCase().includes(needle.toLowerCase());

/** The criterion in force, as the text it was set from (a trimmed, lower-cased author), or `null`. */
const inForce = (f: LogFilter | null): string | null => {
  const author = f?.author?.trim();
  return author ? author.toLowerCase() : null;
};

/**
 * The rows to show, in order: "Clear filter" when a filter is in force (whatever its criteria), then the authors,
 * narrowed to those whose name or e-mail contains the typed text (any case) once there is one.
 */
export function authorRows(authors: readonly AuthorChoice[], text: string, filter: LogFilter | null): AuthorRow[] {
  const typed = text.trim();
  const now = inForce(filter);
  const rows: AuthorRow[] = [];
  if (filter !== null) rows.push({ kind: 'clear', id: 'clear' });
  for (const a of authors) {
    if (typed !== '' && !has(a.name, typed) && !has(a.email, typed)) continue;
    const value = a.email || a.name;
    const current = now === value.toLowerCase();
    rows.push({ kind: 'author', id: `author:${authorKey(a)}`, value, name: a.name, current });
  }
  return rows;
}

/**
 * `f` with the author a row stands for; the author already in force is taken off again; `clear` drops everything.
 * `null` when nothing is left.
 */
export function applyRow(f: LogFilter | null, row: AuthorRow): LogFilter | null {
  if (row.kind === 'clear') return null;
  const next: LogFilter = { ...f };
  if (row.current) delete next.author;
  else next.author = row.value;
  return Object.keys(next).length === 0 ? null : next;
}
