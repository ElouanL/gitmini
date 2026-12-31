import { describe, expect, it } from 'vitest';
import { createConflictSim } from './conflict-sim';

type View = 'markers' | 'ours' | 'theirs';

/** Every line the conflict diff of `path` shows in `view`, in order. */
const shown = (sim: ReturnType<typeof createConflictSim>, path: string, view: View): string[] =>
  (sim.diff(path, view)?.hunks ?? []).flatMap((h) => h.lines).map((l) => l.text);

const isMarker = (line: string): boolean => /^[<=>]{7}(?: |$)/.test(line);

describe('conflict simulation', () => {
  it('leaves two blocks of git markers, as git writes them, in the worktree file of src/parser.ts', () => {
    const markers = shown(createConflictSim(), 'src/parser.ts', 'markers').filter(isMarker);
    const block = ['<'.repeat(7) + ' HEAD', '='.repeat(7), '>'.repeat(7) + ' 0000000 (Fix parser)'];
    expect(markers).toEqual([...block, ...block]);
  });

  it('keeps the other block, markers included, when one block is resolved, and says how many are left', () => {
    const sim = createConflictSim();
    expect(sim.resolveChunk('src/parser.ts', 'theirs', 0)).toBe(1);
    const afterFirst = shown(sim, 'src/parser.ts', 'markers');
    expect(afterFirst).toContain('  const tokens = lex(input, { recover: true });');
    expect(afterFirst).not.toContain('  const tokens = lex(input, { strict: true });');
    expect(afterFirst).toContain('export const MAX_DEPTH = 32;');
    expect(afterFirst.filter(isMarker)).toHaveLength(3);

    expect(sim.resolveChunk('src/parser.ts', 'ours', 0)).toBe(0);
    const resolved = shown(sim, 'src/parser.ts', 'markers');
    expect(resolved).toContain('export const MAX_DEPTH = 32;');
    expect(resolved).not.toContain('export const MAX_DEPTH = 64;');
    expect(resolved.some(isMarker)).toBe(false);
    expect(sim.resolveChunk('src/parser.ts', 'ours', 0)).toBeNull();
  });

  it('has no block to resolve in the file deleted by us, and knows nothing of other files', () => {
    const sim = createConflictSim();
    expect(sim.resolveChunk('src/lexer.ts', 'ours', 0)).toBeNull();
    expect(sim.resolveChunk('src/other.ts', 'ours', 0)).toBeNull();
    expect(sim.diff('src/other.ts', 'markers')).toBeNull();
    expect(shown(sim, 'src/lexer.ts', 'markers').some(isMarker)).toBe(false);
  });
});
