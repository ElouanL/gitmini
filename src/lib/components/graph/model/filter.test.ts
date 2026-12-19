import { describe, expect, it } from 'vitest';
import { sameFilter } from './filter';

describe('graph filter model', () => {
  it('compares criteria, not objects', () => {
    expect(sameFilter(null, null)).toBe(true);
    expect(sameFilter({ author: 'a' }, { author: 'a', message: null })).toBe(true);
    expect(sameFilter({ author: 'a' }, { author: 'b' })).toBe(false);
    expect(sameFilter({ author: 'a' }, null)).toBe(false);
  });
});
