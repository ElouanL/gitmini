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

// The marker lines of a conflicted file, built from their pieces so that this source never holds a line that
// `git diff --check` or an editor reads as an unresolved merge of its own.
const OURS_LINE = `${'<'.repeat(7)} HEAD`;
const SEPARATOR_LINE = '='.repeat(7);
const THEIRS_LINE = `${'>'.repeat(7)} 0000000 (Fix parser)`;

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
${OURS_LINE}
  const tokens = lex(input, { strict: true });
${SEPARATOR_LINE}
  const tokens = lex(input, { recover: true });
${THEIRS_LINE}
  return tokens.map(toNode);
}

${OURS_LINE}
export const MAX_DEPTH = 32;
${SEPARATOR_LINE}
export const MAX_DEPTH = 64;
${THEIRS_LINE}
`,
  },
  // Deleted by us: git leaves their version in the worktree, with no markers.
  'src/lexer.ts': { ours: null, theirs: LEXER, work: LEXER },
};

const lines = (text: string | null): string[] => (text === null ? [] : text.replace(/\n$/, '').split('\n'));

const OPENING_MARKER = /^<{7}(?: |$)/;
const SEPARATOR_MARKER = /^={7}$/;
const CLOSING_MARKER = /^>{7}(?: |$)/;

/** Where line `l` leaves the reader, inside a block: past the marker that ends `part`, or still in `part`. */
function partAfter(part: 'ours' | 'theirs', l: string): 'ours' | 'theirs' | 'out' {
  if (part === 'ours') return SEPARATOR_MARKER.test(l) ? 'theirs' : 'ours';
  return CLOSING_MARKER.test(l) ? 'out' : 'theirs';
}

/**
 * `work` with conflict block `chunk` (from 0, in file order) replaced by `side`'s lines, markers dropped; the other
 * blocks keep theirs. `null` when there is no such block.
 */
function replaceChunk(work: string[], side: ConflictSide, chunk: number): string[] | null {
  let seen = -1;
  let part: 'out' | 'ours' | 'theirs' = 'out';
  const out: string[] = [];
  for (const l of work) {
    if (part === 'out') {
      if (OPENING_MARKER.test(l) && ++seen === chunk) part = 'ours';
      else out.push(l);
      continue;
    }
    const next = partAfter(part, l);
    // A marker line moves the reader on and is dropped; any other line of the chosen side is kept.
    if (next === part && part === side) out.push(l);
    part = next;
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
      return next.filter((l) => OPENING_MARKER.test(l)).length;
    },
  };
}
