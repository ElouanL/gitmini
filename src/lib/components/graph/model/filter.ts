// Graph filter: what the filter bar holds (`FilterDraft`, strings as typed) and what is sent to `log_page`
// (`LogFilter`). Nothing is hidden by a filter: the rows that do not satisfy it stay in the list and are dimmed.
// Pure: no store, no DOM.
import type { LogFilter, MergeFilter } from '$lib/ipc/types';

/** The fields of the filter bar as typed; dates are `YYYY-MM-DD` (local days), `merges` is empty for "all commits". */
export interface FilterDraft {
  author: string;
  committer: string;
  message: string;
  sha: string;
  reference: string;
  since: string;
  until: string;
  merges: '' | MergeFilter;
}

export const EMPTY_DRAFT: Readonly<FilterDraft> = {
  author: '', committer: '', message: '', sha: '', reference: '', since: '', until: '', merges: '',
};

const DAY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;

/** Epoch seconds of the first (`end` false) or last (`end` true) second of a local day; `null` if not a date. */
export function daySeconds(day: string, end: boolean): number | null {
  const m = DAY_RE.exec(day.trim());
  if (!m) return null;
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const at = end ? new Date(y, mo - 1, d, 23, 59, 59) : new Date(y, mo - 1, d, 0, 0, 0);
  // `new Date(2026, 1, 31)` rolls over to March: an impossible day is not a day.
  if (at.getFullYear() !== y || at.getMonth() !== mo - 1 || at.getDate() !== d) return null;
  return Math.floor(at.getTime() / 1000);
}

/** The local day (`YYYY-MM-DD`) of an instant in seconds. */
export function dayOf(seconds: number): string {
  const d = new Date(seconds * 1000);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** A criterion that carries a value (the backend sends `null`, a draft leaves the key out). */
const isSet = <T>(v: T | null | undefined): v is T => v !== null && v !== undefined;

const text = (s: string): string | undefined => {
  const t = s.trim();
  return t === '' ? undefined : t;
};

/** The criteria to send, or `null` when the draft has none (blank text and unreadable dates count for nothing). */
export function toFilter(d: FilterDraft): LogFilter | null {
  const f: LogFilter = {};
  const author = text(d.author);
  const committer = text(d.committer);
  const message = text(d.message);
  const sha = text(d.sha);
  const reference = text(d.reference);
  const since = daySeconds(d.since, false);
  const until = daySeconds(d.until, true);
  if (author) f.author = author;
  if (committer) f.committer = committer;
  if (message) f.message = message;
  if (sha) f.sha = sha;
  if (reference) f.reference = reference;
  if (since !== null) f.since = since;
  if (until !== null) f.until = until;
  if (d.merges) f.merges = d.merges;
  return Object.keys(f).length === 0 ? null : f;
}

/** The fields to show for a filter in force (the bar is reopened with what is applied). */
export function toDraft(f: LogFilter | null): FilterDraft {
  if (!f) return { ...EMPTY_DRAFT };
  return {
    author: f.author ?? '',
    committer: f.committer ?? '',
    message: f.message ?? '',
    sha: f.sha ?? '',
    reference: f.reference ?? '',
    since: isSet(f.since) ? dayOf(f.since) : '',
    until: isSet(f.until) ? dayOf(f.until) : '',
    merges: f.merges ?? '',
  };
}

const KEYS = ['author', 'committer', 'message', 'sha', 'reference', 'since', 'until', 'merges'] as const;

/** Same criteria (the page is not fetched again for an unchanged filter). */
export function sameFilter(a: LogFilter | null, b: LogFilter | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return KEYS.every((k) => (a[k] ?? null) === (b[k] ?? null));
}

/** Number of criteria in force. */
export function criteriaCount(f: LogFilter | null): number {
  return f ? KEYS.filter((k) => isSet(f[k])).length : 0;
}
