// GF-01 — Graph filter: the author filter, a popover hanging from the funnel of the AUTHOR column. A commit by another author
// stays in the list, dimmed (`data-filtered`); the filter never hides a row. Fixture: linear + three commits by two other authors.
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
  test('GF-01 — picking an author dims the other authors\' commits, Escape keeps the filter, and clearing gives everything back', async ({ app, repo }) => {
    const head = repo.git('rev-parse', 'HEAD');
    const all = repo.git('log', '--format=%H').split('\n').sort();
    expect(all).toHaveLength(13); // ten commits of the fixture and ours

    await app.waitFor('graph-row', { loaded: true });
    expect(await rows(app, true)).toEqual([]); // no filter: nothing is dimmed

    // The funnel of the AUTHOR column opens the popover hanging from it, with the focus in its field and the authors of the history listed.
    await app.click('graph-author-filter-btn');
    await app.waitFor('graph-filter');
    await expect.poll(() => app.activeTestId()).toBe('graph-filter-input');
    await expect(app.byTid('graph-filter-option', { kind: 'author' })).not.toHaveCount(0);
    await expect(app.byTid('graph-filter-option', { kind: 'clear' })).toHaveCount(0); // no filter yet

    // Typing narrows the list (name or e-mail, any case); Enter picks the first author and closes the popover. The lit rows are
    // what `git log --author` says; the others are still there, dimmed. The funnel is lit.
    await app.type('graph-filter-input', 'ALICE');
    await app.press('Enter');
    await app.waitGone('graph-filter');
    const alice = repo.git('log', '-i', '--author=alice', '--format=%H').split('\n').sort();
    expect(alice).toHaveLength(2);
    await expect.poll(() => rows(app, false)).toEqual(alice);
    expect(await rows(app, true)).toEqual(all.filter((o) => !alice.includes(o)));
    await expect(app.byTid('graph-author-filter-btn')).toHaveAttribute('data-lit', 'true');

    // Escape closes the popover, NOT the filter: the rows stay dimmed. The active author is ticked, and Clear filter is offered.
    await app.click('graph-author-filter-btn');
    await expect(app.byTid('graph-filter-option', { kind: 'author', current: 'true' })).toHaveCount(1);
    await expect(app.byTid('graph-filter-option', { kind: 'clear' })).toHaveCount(1);
    await app.press('Escape');
    await app.waitGone('graph-filter');
    await expect.poll(() => rows(app, false)).toEqual(alice);

    // Another author replaces the first one.
    const bobs = repo.git('log', '-i', '--author=bob', '--format=%H').split('\n').sort();
    await app.click('graph-author-filter-btn');
    await app.type('graph-filter-input', 'bob');
    await app.press('Enter');
    await app.waitGone('graph-filter');
    await expect.poll(() => rows(app, false)).toEqual(bobs);
    expect(await rows(app, true)).toEqual(all.filter((o) => !bobs.includes(o)));

    // Clear filter: every row is back and the funnel is not lit any more.
    await app.click('graph-author-filter-btn');
    await app.click('graph-filter-option', { kind: 'clear' });
    await app.waitGone('graph-filter');
    await expect.poll(() => rows(app, true)).toEqual([]);
    await expect(app.byTid('graph-author-filter-btn')).toHaveAttribute('data-lit', 'false');

    // A filter is a read: the repository is as it was.
    expect(repo.git('rev-parse', 'HEAD')).toBe(head);
    expect(repo.git('status', '--porcelain')).toBe('');
  });
});
