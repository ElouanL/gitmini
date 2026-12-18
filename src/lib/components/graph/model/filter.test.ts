import { describe, expect, it } from 'vitest';
import { EMPTY_DRAFT, criteriaCount, dayOf, daySeconds, sameFilter, toDraft, toFilter } from './filter';

describe('graph filter model', () => {
  it('a draft with nothing in it is no filter, blank text and unreadable dates included', () => {
    expect(toFilter({ ...EMPTY_DRAFT })).toBeNull();
    expect(toFilter({ ...EMPTY_DRAFT, author: '   ', since: 'soon', until: '2026-02-31' })).toBeNull();
  });

  it('keeps what is filled in, trimmed, and nothing else', () => {
    expect(toFilter({ ...EMPTY_DRAFT, author: ' alice ', message: 'fix', merges: 'exclude' })).toEqual({ author: 'alice', message: 'fix', merges: 'exclude' });
  });

  it('a day runs from its first to its last local second', () => {
    const start = daySeconds('2026-03-05', false)!;
    const end = daySeconds('2026-03-05', true)!;
    expect(end - start).toBe(86_399);
    expect(dayOf(start)).toBe('2026-03-05');
    expect(dayOf(end)).toBe('2026-03-05');
    expect(toFilter({ ...EMPTY_DRAFT, since: '2026-03-05', until: '2026-03-05' })).toEqual({ since: start, until: end });
  });

  it('refuses a day that does not exist', () => {
    expect(daySeconds('2026-02-30', false)).toBeNull();
    expect(daySeconds('2026-13-01', false)).toBeNull();
    expect(daySeconds('', false)).toBeNull();
  });

  it('a filter in force comes back as the same draft', () => {
    const draft = { ...EMPTY_DRAFT, author: 'zoe', committer: 'carol', message: 'x', sha: 'ab12', reference: 'v1', since: '2026-01-02', until: '2026-01-09', merges: 'only' as const };
    expect(toDraft(toFilter(draft))).toEqual(draft);
    expect(toDraft(null)).toEqual(EMPTY_DRAFT);
  });

  it('compares criteria, not objects, and counts them', () => {
    expect(sameFilter(null, null)).toBe(true);
    expect(sameFilter({ author: 'a' }, { author: 'a', message: null })).toBe(true);
    expect(sameFilter({ author: 'a' }, { author: 'b' })).toBe(false);
    expect(sameFilter({ author: 'a' }, null)).toBe(false);
    expect(criteriaCount(null)).toBe(0);
    expect(criteriaCount({ author: 'a', since: 5, merges: null })).toBe(2);
  });
});
