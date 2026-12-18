import { describe, expect, it } from 'vitest';
import type { LogPage } from '../ipc/types';
import { makeLogPage } from '../test/fixtures';
import { matchedRows } from './log-filter';

const page = (): LogPage => makeLogPage(60, 60, 0, 60);
const subjects = (p: LogPage, rows: number[] | null) => (rows ?? []).map((r) => p.rows[r]!.summary);

describe('mock graph filter', () => {
  it('reports nothing for a filter without criterion', () => {
    expect(matchedRows(page(), {})).toBeNull();
    expect(matchedRows(page(), { author: '  ', merges: null })).toBeNull();
  });

  it('author: name or e-mail, any case', () => {
    const p = page();
    const alice = matchedRows(p, { author: 'ALICE' })!;
    expect(alice.length).toBe(30);
    expect(new Set(alice.map((r) => p.rows[r]!.author))).toEqual(new Set([0]));
    expect(matchedRows(p, { author: 'bob@example' })!.length).toBe(30);
    expect(matchedRows(p, { author: 'nobody' })).toEqual([]);
  });

  it('criteria are ANDed; sha is a hex prefix; reference looks at the labels; merges at the parents', () => {
    const p = page();
    expect(matchedRows(p, { reference: 'feature/log' })).toEqual([5]);
    expect(matchedRows(p, { reference: 'feature/log', author: 'bob' })!.length + matchedRows(p, { reference: 'feature/log', author: 'alice' })!.length).toBe(1);
    expect(matchedRows(p, { sha: p.rows[7]!.oid })).toEqual([7]); // the mock oids share a long run of zeros: only a full one tells rows apart
    expect(matchedRows(p, { sha: 'xyz' })).toEqual([]);
    expect(matchedRows(p, { merges: 'only' })).toEqual([]);
    expect(matchedRows(p, { merges: 'exclude' })!.length).toBe(60);
  });

  it('dates are inclusive on author time', () => {
    const p = page();
    const t = p.rows[10]!.time;
    expect(matchedRows(p, { since: t, until: t })).toEqual([10]);
    expect(subjects(p, matchedRows(p, { since: t }))).toHaveLength(11);
  });
});
