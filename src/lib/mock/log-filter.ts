// Mock of the graph filter (`log_page { filter }`): same rules as the backend, on what the mock rows have. The mock has
// no commit body and no separate committer, so the message criterion looks at the subject and the committer one at the
// author.
import type { GraphRow, LogFilter, LogPage } from '../ipc/types';

const has = (hay: string, needle: string): boolean => hay.toLowerCase().includes(needle.trim().toLowerCase());
const present = <T>(v: T | null | undefined): v is T => v !== null && v !== undefined;
const given = (s: string | null | undefined): s is string => present(s) && s.trim() !== '';
const isHexPrefix = (oid: string, sha: string): boolean =>
  /^[0-9a-f]+$/i.test(sha.trim()) && oid.startsWith(sha.trim().toLowerCase());

/** A row with what the criteria look at: its author (name and e-mail) and whether it is a merge. */
interface Candidate {
  row: GraphRow;
  who: string;
  merge: boolean;
}

type Test = (c: Candidate) => boolean;

/** One test per criterion `f` gives (blank text counts as absent): none when `f` has no criterion. */
function testsOf(f: LogFilter): Test[] {
  const { author, committer, message, sha, reference, since, until, merges } = f;
  const tests: Test[] = [];
  if (given(author)) tests.push((c) => has(c.who, author));
  if (given(committer)) tests.push((c) => has(c.who, committer));
  if (given(message)) tests.push((c) => has(c.row.summary, message));
  if (given(sha)) tests.push((c) => isHexPrefix(c.row.oid, sha));
  if (given(reference)) tests.push((c) => c.row.refs.some((l) => has(l.name, reference)));
  if (present(since)) tests.push((c) => c.row.time >= since);
  if (present(until)) tests.push((c) => c.row.time <= until);
  if (present(merges)) tests.push((c) => c.merge === (merges === 'only'));
  return tests;
}

/** The ranks of the rows of `page` that satisfy `f`, or `null` when `f` has no criterion. */
export function matchedRows(page: LogPage, f: LogFilter): number[] | null {
  const tests = testsOf(f);
  if (tests.length === 0) return null;
  const out: number[] = [];
  page.rows.forEach((row, i) => {
    const who = page.authors[row.author];
    const merge = row.kind !== 'stash' && row.parents.length > 1;
    const candidate: Candidate = { row, who: `${who?.name ?? ''}\n${who?.email ?? ''}`, merge };
    if (tests.every((test) => test(candidate))) out.push(page.start + i);
  });
  return out;
}
