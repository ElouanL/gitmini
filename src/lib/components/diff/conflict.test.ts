import { describe, expect, it } from 'vitest';
import type { ConflictKind, Hunk } from '$lib/ipc/types';
import { conflictChunks, conflictLabels, conflictSideLabel, conflictTabs, resolvableSides, resolveSideText, resolveSideTitle, sideOutcome } from './conflict';

describe('onglets de conflit', () => {
  it("Both-* : markers, bears and theirs", () => {
    expect(conflictTabs('both-modified')).toEqual(['markers', 'ours', 'theirs']);
    expect(conflictTabs('both-added')).toEqual(['markers', 'ours', 'theirs']);
  });

  it("one side for added-by-* and deleted-by-*: the one that exists", () => {
    const cases: [ConflictKind, string[]][] = [
      ['added-by-us', ['markers', 'ours']],
      ['deleted-by-them', ['markers', 'ours']],
      ['added-by-them', ['markers', 'theirs']],
      ['deleted-by-us', ['markers', 'theirs']],
      ['both-deleted', ['markers']],
    ];
    for (const [kind, tabs] of cases) expect(conflictTabs(kind), kind).toEqual(tabs);
  });

  it("Marketers is always the first tab (default)", () => {
    for (const k of ['both-modified', 'deleted-by-us', 'both-deleted', null] as const) expect(conflictTabs(k)[0]).toBe('markers');
  });
});

describe("side-worded", () => {
  it("rebase: base (onto) and your commit", () => {
    expect(conflictLabels({ kind: 'rebase' })).toEqual({ ours: 'ours.rebase', theirs: 'theirs.rebase' });
  });
  it("merge : HEAD and the incoming branch", () => {
    expect(conflictLabels({ kind: 'merge', incoming: 'feature' })).toEqual({ ours: 'ours.head', theirs: 'theirs.merge' });
  });
  it("without operation (stash applied)", () => {
    expect(conflictLabels(null)).toEqual({ ours: 'ours.head', theirs: 'theirs.stash' });
  });
});

describe('"Take ours / theirs"', () => {
  const kinds: ConflictKind[] = ['both-modified', 'both-added', 'both-deleted', 'added-by-us', 'added-by-them', 'deleted-by-us', 'deleted-by-them'];

  it('offers both sides for every conflict that has content, none when both sides deleted the file', () => {
    for (const kind of kinds) expect(resolvableSides(kind), kind).toEqual(kind === 'both-deleted' ? [] : ['ours', 'theirs']);
    expect(resolvableSides(null)).toEqual([]);
    expect(resolvableSides(undefined)).toEqual([]);
  });

  it('taking a side keeps its version, or deletes the file when that side deleted it (same rule as the tabs)', () => {
    const cases: [ConflictKind, 'keep' | 'delete', 'keep' | 'delete'][] = [
      ['both-modified', 'keep', 'keep'],
      ['both-added', 'keep', 'keep'],
      ['added-by-us', 'keep', 'delete'],
      ['added-by-them', 'delete', 'keep'],
      ['deleted-by-us', 'delete', 'keep'],
      ['deleted-by-them', 'keep', 'delete'],
    ];
    for (const [kind, ours, theirs] of cases) {
      expect([sideOutcome(kind, 'ours'), sideOutcome(kind, 'theirs')], kind).toEqual([ours, theirs]);
    }
  });

  it('names the sides after the operation: in a rebase "ours" is the base, "theirs" your commit', () => {
    expect(conflictSideLabel('ours', { kind: 'rebase' })).toBe('Base (onto)');
    expect(conflictSideLabel('theirs', { kind: 'rebase' })).toBe('Your commit');
    expect(conflictSideLabel('ours', { kind: 'merge', incoming: 'refs/heads/feature' })).toBe('HEAD');
    expect(conflictSideLabel('theirs', { kind: 'merge', incoming: 'refs/heads/feature' })).toBe('feature');
    expect(conflictSideLabel('theirs', null)).toBe('Stash applied');
  });

  it('button text keeps git\'s vocabulary and says which side it is; the tooltip says what happens to the file', () => {
    expect(resolveSideText('ours', { kind: 'rebase' })).toBe('Take ours: Base (onto)');
    expect(resolveSideText('theirs', { kind: 'cherry-pick' })).toBe('Take theirs: Applied commit');
    expect(resolveSideTitle('both-modified', 'theirs', { kind: 'rebase' })).toBe('Resolve with the version from Your commit and mark the file as resolved');
    expect(resolveSideTitle('deleted-by-us', 'ours', { kind: 'merge', incoming: 'feature' })).toBe('Resolve by deleting the file: HEAD deleted it');
  });
});

describe('blocs de conflit (resolve_chunk)', () => {
  const diffOf = (...hunks: string[][]): { hunks: Hunk[] } => ({
    hunks: hunks.map((texts) => ({ header: '', oldStart: 1, oldLines: 0, newStart: 1, newLines: 0, lines: texts.map((text, i) => ({ kind: 'add' as const, text, oldNo: null, newNo: i + 1 })) })),
  });

  it('two blocks give two chunks with the lines of each side and the markers', () => {
    const chunks = conflictChunks(
      diffOf(['before', '<<<<<<< HEAD', 'ours 1', '=======', 'theirs 1', '>>>>>>> topic', 'mid', '<<<<<<< HEAD', 'ours 2', '||||||| base', 'base 2', '=======', 'theirs 2', '>>>>>>> topic']),
    );
    const at = (lineIndex: number) => ({ hunkIndex: 0, lineIndex });
    expect(chunks).toEqual([
      { index: 0, start: at(1), ours: [at(2)], theirs: [at(4)], markers: [at(1), at(3), at(5)] },
      { index: 1, start: at(7), ours: [at(8)], theirs: [at(12)], markers: [at(7), at(9), at(11), at(13)] },
    ]);
  });

  it('reads across hunks, ignores CR and a context kind, and skips noeol lines', () => {
    const d = diffOf(['<<<<<<< HEAD\r', 'ours'], ['=======', 'theirs', '>>>>>>> t'], ['x']);
    d.hunks[0]!.lines.splice(1, 0, { kind: 'noeol', text: '\\ No newline', oldNo: null, newNo: null });
    const [c] = conflictChunks(d);
    expect(c).toEqual({
      index: 0,
      start: { hunkIndex: 0, lineIndex: 0 },
      ours: [{ hunkIndex: 0, lineIndex: 2 }],
      theirs: [{ hunkIndex: 1, lineIndex: 1 }],
      markers: [{ hunkIndex: 0, lineIndex: 0 }, { hunkIndex: 1, lineIndex: 0 }, { hunkIndex: 1, lineIndex: 2 }],
    });
  });

  it('no marker, a lone marker or an unterminated block give no chunk', () => {
    expect(conflictChunks(null)).toEqual([]);
    expect(conflictChunks(diffOf(['a', 'b']))).toEqual([]);
    expect(conflictChunks(diffOf(['a', '=======', 'b']))).toEqual([]);
    expect(conflictChunks(diffOf(['<<<<<<< HEAD', 'a', '=======', 'b']))).toEqual([]);
    expect(conflictChunks(diffOf(['<<<<<<<x', 'a', '=======', 'b', '>>>>>>>']))).toEqual([]);
  });
});
