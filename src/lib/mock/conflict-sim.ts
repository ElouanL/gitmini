// The two files the `conflict` scenario leaves in conflict (`src/parser.ts` changed on both sides, `src/lexer.ts`
// deleted by us), with enough text for the conflict diff of the viewer: the worktree file as git leaves it (markers
// included) and each side's version compared with it, as `diff_file` answers for `{ kind: 'conflict', view }`.
import type { ConflictSide } from '../ipc/commands';
import type { ConflictView, FileDiff } from '../ipc/types';
import { fileDiffOf } from './diff-sim';

interface ConflictFile {
  /** Stage 2 (the branch rebased onto, or HEAD); `null` when that side deleted the file. */
  ours: string | null;
  /** Stage 3; `null` when that side deleted the file. */
  theirs: string | null;
  /** What the worktree holds. */
  work: string;
}

// The marker lines of a conflicted file. They are built from their pieces so that this source never holds a line that
// looks like an unresolved merge of its own.
const MARK_OURS = '<'.repeat(7);
const MARK_SEPARATOR = '='.repeat(7);
const MARK_THEIRS = '>'.repeat(7);
const OURS_LABEL = `${MARK_OURS} HEAD`;
const THEIRS_LABEL = `${MARK_THEIRS} 0000000 (Fix parser)`;
const OURS_LINE = new RegExp(`^${MARK_OURS}(?: |$)`);
const SEPARATOR_LINE = new RegExp(`^${MARK_SEPARATOR}$`);
const THEIRS_LINE = new RegExp(`^${MARK_THEIRS}(?: |$)`);

const LEXER = `export interface Token {
  kind: 'word' | 'number' | 'punct';
  text: string;
}

export function lex(input: string): Token[] {
  return input.split(/\\s+/).filter(Boolean).map((text) => ({ kind: 'word', text }));
}
`;

const FILES: Record<string, ConflictFile> = {
  'src/parser.ts': {
    ours: `import { lex } from './lexer';

export function parse(input: string): Node[] {
  const tokens = lex(input, { strict: true });
  return tokens.map(toNode);
}

export const MAX_DEPTH = 32;
`,
    theirs: `import { lex } from './lexer';

export function parse(input: string): Node[] {
  const tokens = lex(input, { recover: true });
  return tokens.map(toNode);
}

export const MAX_DEPTH = 64;
`,
    work: `import { lex } from './lexer';

export function parse(input: string): Node[] {
${OURS_LABEL}
  const tokens = lex(input, { strict: true });
${MARK_SEPARATOR}
  const tokens = lex(input, { recover: true });
${THEIRS_LABEL}
  return tokens.map(toNode);
}

${OURS_LABEL}
export const MAX_DEPTH = 32;
${MARK_SEPARATOR}
export const MAX_DEPTH = 64;
${THEIRS_LABEL}
`,
  },
  // Deleted by us: git leaves their version in the worktree, with no markers.
  'src/lexer.ts': { ours: null, theirs: LEXER, work: LEXER },
};

const lines = (text: string | null): string[] => (text === null ? [] : text.replace(/\n$/, '').split('\n'));

type Part = 'out' | 'ours' | 'theirs';

/** Inside a block: the line that ends the part being read, and the part that follows it. */
const PART_END: Record<'ours' | 'theirs', { marker: RegExp; next: Part }> = {
  ours: { marker: SEPARATOR_LINE, next: 'theirs' },
  theirs: { marker: THEIRS_LINE, next: 'out' },
};

/**
 * `work` with conflict block `chunk` (from 0, in file order) replaced by `side`'s lines, markers dropped; the other
 * blocks keep theirs. `null` when there is no such block.
 */
function replaceChunk(work: string[], side: ConflictSide, chunk: number): string[] | null {
  let seen = -1;
  let part: Part = 'out';
  const out: string[] = [];
  for (const l of work) {
    if (part === 'out') {
      if (OURS_LINE.test(l) && ++seen === chunk) part = 'ours';
      else out.push(l);
      continue;
    }
    const end: { marker: RegExp; next: Part } = PART_END[part];
    if (end.marker.test(l)) part = end.next;
    else if (part === side) out.push(l);
  }
  return seen >= chunk ? out : null;
}

/** The simulated conflict files: what `diff_file` shows for them and how `resolve_chunk` edits the worktree content. */
export function createConflictSim() {
  const work = new Map<string, string[]>();
  const workOf = (path: string): string[] | null => work.get(path) ?? (FILES[path] ? lines(FILES[path].work) : null);
  return {
    /** The conflict diff of `path` in `view`, or `null` when the file is not one of the simulated conflicts. */
    diff(path: string, view: ConflictView, context?: number): FileDiff | null {
      const f = FILES[path];
      const w = workOf(path);
      if (!f || !w) return null;
      const old = view === 'markers' ? [] : lines(view === 'ours' ? f.ours : f.theirs);
      return fileDiffOf(path, old, w, context);
    },
    /** Resolves one block; returns how many blocks are left, or `null` when `path` has no such block. */
    resolveChunk(path: string, side: ConflictSide, chunk: number): number | null {
      const w = workOf(path);
      const next = w && replaceChunk(w, side, chunk);
      if (!next) return null;
      work.set(path, next);
      return next.filter((l) => OURS_LINE.test(l)).length;
    },
  };
}
