import { describe, expect, it } from 'vitest';
import type { LogPage } from '$lib/ipc/types';
import { applyRow, authorRows, authorsOf, type AuthorChoice } from './author-filter';

const row = (author: number) => ({ author }) as LogPage['rows'][number];
const page = (start: number, authors: AuthorChoice[], rows: number[]): LogPage => ({ start, authors, rows: rows.map(row) }) as LogPage;

const ALICE = { name: 'Alice Martin', email: 'alice@example.org' };
const BOB = { name: 'Bob Durand', email: 'bob@example.org' };

describe('authorsOf', () => {
  it('lists each author once, by e-mail in any case, in the order the history shows them', () => {
    const pages = [page(500, [{ name: 'Carol', email: 'carol@example.org' }, ALICE], [0, 1]), page(0, [ALICE, BOB, { name: 'alice martin', email: 'ALICE@example.org' }], [1, 0, 2])];
    expect(authorsOf(pages).map((a) => a.email)).toEqual(['bob@example.org', 'alice@example.org', 'carol@example.org']);
  });

  it('an author without an e-mail is told apart by the name; nobody is nobody', () => {
    const p = page(0, [{ name: 'Ghost', email: '' }, { name: '', email: '' }], [0, 0, 1]);
    expect(authorsOf([p])).toEqual([{ name: 'Ghost', email: '' }]);
    expect(authorsOf([])).toEqual([]);
  });

  it('only counts the authors of rows that are loaded', () => {
    expect(authorsOf([page(0, [ALICE, BOB], [0, 0])]).map((a) => a.name)).toEqual(['Alice Martin']);
  });
});

describe('authorRows', () => {
  const authors = [ALICE, BOB, { name: 'Ghost', email: '' }];

  it('nothing typed: every author, and no Clear filter without a filter', () => {
    expect(authorRows(authors, '', null).map((r) => r.id)).toEqual(['author:alice@example.org', 'author:bob@example.org', 'author:ghost']);
    expect(authorRows(authors, '   ', null)).toHaveLength(3);
  });

  it('a filter in force puts Clear filter first, whatever its criteria', () => {
    expect(authorRows(authors, '', { message: 'x' })[0]).toEqual({ kind: 'clear', id: 'clear' });
    expect(authorRows(authors, '', { author: 'bob@example.org' })[0]!.kind).toBe('clear');
  });

  it('typed text narrows by name or e-mail, any case', () => {
    expect(authorRows(authors, 'MART', null).map((r) => r.id)).toEqual(['author:alice@example.org']);
    expect(authorRows(authors, 'bob@', null).map((r) => r.id)).toEqual(['author:bob@example.org']);
    expect(authorRows(authors, 'example', null)).toHaveLength(2);
    expect(authorRows(authors, 'nobody', null)).toEqual([]);
  });

  it('the author in force is marked, whatever the case it was typed in', () => {
    const rows = authorRows(authors, '', { author: ' BOB@example.org ' });
    expect(rows.flatMap((r) => (r.kind === 'author' && r.current ? [r.value] : []))).toEqual(['bob@example.org']);
    expect(authorRows(authors, '', { author: 'ghost' }).flatMap((r) => (r.kind === 'author' && r.current ? [r.value] : []))).toEqual(['Ghost']);
  });

  it('an author without an e-mail filters on the name', () => {
    const ghost = authorRows(authors, 'gho', null)[0]!;
    expect(ghost).toMatchObject({ kind: 'author', value: 'Ghost', name: 'Ghost' });
  });
});

describe('applyRow', () => {
  const [alice] = authorRows([ALICE], '', null);

  it('sets the author and keeps the other criteria as they are', () => {
    expect(applyRow(null, alice!)).toEqual({ author: 'alice@example.org' });
    expect(applyRow({ message: 'x', author: 'bob@example.org' }, alice!)).toEqual({ message: 'x', author: 'alice@example.org' });
  });

  it('the author already in force is taken off again; nothing left is no filter', () => {
    const f = { author: 'alice@example.org', message: 'x' };
    const current = authorRows([ALICE], '', f).find((r) => r.kind === 'author')!;
    expect(applyRow(f, current)).toEqual({ message: 'x' });
    expect(applyRow({ author: 'alice@example.org' }, authorRows([ALICE], '', { author: 'alice@example.org' }).find((r) => r.kind === 'author')!)).toBeNull();
  });

  it('Clear filter drops everything', () => {
    expect(applyRow({ author: 'a', message: 'x', merges: 'only' }, { kind: 'clear', id: 'clear' })).toBeNull();
  });
});
