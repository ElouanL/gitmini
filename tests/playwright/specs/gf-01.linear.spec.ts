// GF-01 — Graph filter: criteria on the commits of the history. A commit that does not satisfy every criterion stays in the
// list, dimmed (`data-filtered`); the filter never hides a row. Fixture: linear + three commits by two other authors.
// The rows that stay lit are compared with `git log`, and the whole flow is checked to leave the repository as it was.
import { expect, test, type App, type SetupFn } from '../support';
import { ALICE, BOB, commitAs } from '../helpers/hist-support';

const T0 = 1_800_400_000;
const SUBJECT = { one: 'alice: first change', two: 'alice: second change', bob: 'bob: one change' } as const;

const withTwoAuthors: SetupFn = (fx) => {
  commitAs(fx, ALICE, SUBJECT.one, { 'a.txt': 'one\n' }, T0);
  commitAs(fx, BOB, SUBJECT.bob, { 'b.txt': 'one\n' }, T0 + 60);
  commitAs(fx, ALICE, SUBJECT.two, { 'a.txt': 'one\ntwo\n' }, T0 + 120);
};

test.use({ scenario: { fixture: 'linear', setup: withTwoAuthors } });

/** Oids of the rows on screen that the filter lets through (`lit`) or pushes back (`dimmed`). */
const rows = (app: App, filtered: boolean): Promise<string[]> =>
  app.byTid('graph-row', { filtered, loaded: true }).evaluateAll((els) => els.map((e) => e.getAttribute('data-oid') ?? '')).then((o) => o.sort());

test.describe('GF-01 — Graph filter', () => {
  test('GF-01 — the author, message and merge criteria dim what does not match, and clearing gives everything back', async ({ app, repo }) => {
    const head = repo.git('rev-parse', 'HEAD');
    const all = repo.git('log', '--format=%H').split('\n').sort();
    expect(all).toHaveLength(13); // ten commits of the fixture and ours

    await app.waitFor('graph-row', { loaded: true });
    expect(await rows(app, true)).toEqual([]); // no filter: nothing is dimmed

    // The toolbar opens the bar, with the focus in its first field.
    await app.click('toolbar-filter-btn');
    await app.waitFor('graph-filter');
    await expect.poll(() => app.activeTestId()).toBe('graph-filter-author');

    // Author: name or e-mail, any case. The lit rows are what `git log --author` says; the others are still there.
    await app.type('graph-filter-author', 'ALICE');
    const alice = repo.git('log', '-i', '--author=alice', '--format=%H').split('\n').sort();
    expect(alice).toHaveLength(2);
    await expect.poll(() => rows(app, false)).toEqual(alice);
    expect(await rows(app, true)).toEqual(all.filter((o) => !alice.includes(o)));
    await expect(app.byTid('graph-filter-status')).toContainText('1 criterion');

    // A second criterion narrows: both must hold.
    await app.type('graph-filter-message', 'second');
    const second = repo.git('log', '-i', '--author=alice', '--grep=second', '--all-match', '--format=%H').split('\n');
    expect(second).toHaveLength(1);
    await expect.poll(() => rows(app, false)).toEqual(second);
    await expect(app.byTid('graph-filter-status')).toContainText('2 criteria');

    // Merges: the history is linear, so "merges only" lights nothing and "no merges" everything the other criteria let through.
    await app.page.selectOption('[data-testid="graph-filter-merges"]', 'only');
    await expect.poll(() => rows(app, false)).toEqual([]);
    await app.page.selectOption('[data-testid="graph-filter-merges"]', 'exclude');
    await expect.poll(() => rows(app, false)).toEqual(second);

    // Clear: every row is back, the bar stays open and empty.
    await app.click('graph-filter-clear-btn');
    await expect.poll(() => rows(app, true)).toEqual([]);
    await expect(app.byTid('graph-filter-author')).toHaveValue('');
    await expect(app.byTid('graph-filter-message')).toHaveValue('');

    // Escape closes the bar and, with it, the filter.
    await app.type('graph-filter-author', 'bob');
    await expect.poll(() => rows(app, false)).toEqual(repo.git('log', '-i', '--author=bob', '--format=%H').split('\n'));
    await app.press('Escape');
    await app.waitGone('graph-filter');
    await expect.poll(() => rows(app, true)).toEqual([]);

    // A filter is a read: the repository is as it was.
    expect(repo.git('rev-parse', 'HEAD')).toBe(head);
    expect(repo.git('status', '--porcelain')).toBe('');
  });
});
