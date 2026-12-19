// Mock of the graph filter (`log_page { filter }`): same rules as the backend, on what the mock rows have. The mock has no
// commit body and no separate committer, so the message criterion looks at the subject and the committer one at the author.
import type { LogFilter, LogPage } from '../ipc/types';

const has = (hay: string, needle: string): boolean => hay.toLowerCase().includes(needle.trim().toLowerCase());
const given = (s: string | null | undefined): s is string => s != null && s.trim() !== '';

/** The ranks of the rows of `page` that satisfy `f`, or `null` when `f` has no criterion. */
export function matchedRows(page: LogPage, f: LogFilter): number[] | null {
  const any = given(f.author) || given(f.committer) || given(f.message) || given(f.sha) || given(f.reference) || f.since != null || f.until != null || f.merges != null;
  if (!any) return null;
  const out: number[] = [];
  page.rows.forEach((r, i) => {
    const who = page.authors[r.author];
    const whoText = `${who?.name ?? ''}\n${who?.email ?? ''}`;
    const merge = r.kind !== 'stash' && r.parents.length > 1;
    const ok =
      (!given(f.author) || has(whoText, f.author)) &&
      (!given(f.committer) || has(whoText, f.committer)) &&
      (!given(f.message) || has(r.summary, f.message)) &&
      (!given(f.sha) || (/^[0-9a-f]+$/i.test(f.sha.trim()) && r.oid.startsWith(f.sha.trim().toLowerCase()))) &&
      (!given(f.reference) || r.refs.some((l) => has(l.name, f.reference!))) &&
      (f.since == null || r.time >= f.since) &&
      (f.until == null || r.time <= f.until) &&
      (f.merges == null || merge === (f.merges === 'only'));
    if (ok) out.push(page.start + i);
  });
  return out;
}
