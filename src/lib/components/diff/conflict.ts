// Conflict files: tabs of the diff (05 "Conflict files") and side labels. Pure functions, tested.
import { t } from '$i18n/index';
import type { ConflictSide } from '$lib/ipc/commands';
import type { ConflictKind, ConflictView, FileDiff, RepoOpState } from '$lib/ipc/types';

/**
 * Conflict tabs. `markers` (worktree contents, highlighted markers) is always there and by default; `ours` (Stage 2 →
 * worktree) and `theirs` (stage 3 → worktree) only appear if their side exists: a conflict `deleted-by-*` /
 * `added-by-*` has only one side.
 */
export function conflictTabs(kind: ConflictKind | null | undefined): ConflictView[] {
  switch (kind) {
    case 'both-modified':
    case 'both-added':
      return ['markers', 'ours', 'theirs'];
    case 'added-by-us':
    case 'deleted-by-them':
      return ['markers', 'ours'];
    case 'added-by-them':
    case 'deleted-by-us':
      return ['markers', 'theirs'];
    default:
      return ['markers'];
  }
}

type OpLike = { kind: RepoOpState['kind']; incoming?: string | null } | null;

/** Worded on both sides: during a rebase bear = "base (onto)", their = "your commit"; otherwise HEAD and enter it. */
export function conflictLabels(op: OpLike): { ours: string; theirs: string } {
  switch (op?.kind) {
    case 'rebase':
      return { ours: 'ours.rebase', theirs: 'theirs.rebase' };
    case 'merge':
      return { ours: 'ours.head', theirs: op.incoming ? 'theirs.merge' : 'theirs.generic' };
    case 'cherry-pick':
      return { ours: 'ours.head', theirs: 'theirs.pick' };
    case 'revert':
      return { ours: 'ours.head', theirs: 'theirs.revert' };
    default:
      return { ours: 'ours.head', theirs: 'theirs.stash' };
  }
}

/** Name of one side of the conflict for the person: "HEAD", "Your commit", the incoming branch... */
export function conflictSideLabel(side: ConflictSide, op: OpLike): string {
  const labels = conflictLabels(op);
  const incoming = op?.incoming?.replace(/^refs\/heads\//, '') ?? '';
  return t(`diff.conflict.label.${side === 'ours' ? labels.ours : labels.theirs}`, { incoming });
}

/** Sides "Take ours / Take theirs" is offered for. None for `both-deleted`: neither side has a version to take. */
export function resolvableSides(kind: ConflictKind | null | undefined): ConflictSide[] {
  return kind && kind !== 'both-deleted' ? ['ours', 'theirs'] : [];
}

/** What taking `side` does to the file: keep that side's version, or delete the file when that side deleted it. */
export function sideOutcome(kind: ConflictKind | null | undefined, side: ConflictSide): 'keep' | 'delete' {
  return conflictTabs(kind).includes(side) ? 'keep' : 'delete';
}

/** Text of the "Take ours / theirs" button and menu entry, e.g. "Take ours: HEAD". */
export function resolveSideText(side: ConflictSide, op: OpLike): string {
  return t(`wt.resolve.${side}`, { label: conflictSideLabel(side, op) });
}

/** Tooltip of the button: what the click does to the file. */
export function resolveSideTitle(kind: ConflictKind | null | undefined, side: ConflictSide, op: OpLike): string {
  return t(`wt.resolve.title.${sideOutcome(kind, side)}`, { label: conflictSideLabel(side, op) });
}

/** A line of the diff, as `hunks[hunkIndex].lines[lineIndex]`. */
export interface LineRef {
  hunkIndex: number;
  lineIndex: number;
}

/**
 * One conflict block of the `markers` view, delimited by `<<<<<<<` … `=======` … `>>>>>>>` (with an optional
 * `|||||||` base section). `index` counts the complete blocks of the file from 0, in order: what
 * `resolve_chunk { chunk }` refers to.
 */
export interface ConflictChunk {
  index: number;
  /** The `<<<<<<<` line. */
  start: LineRef;
  ours: LineRef[];
  theirs: LineRef[];
  /** The marker lines (`<<<<<<<`, `|||||||`, `=======`, `>>>>>>>`). */
  markers: LineRef[];
}

const MARKER_KIND = /^(?:(<{7})|(\|{7})|(={7})|(>{7}))(?: |$)/;

type ChunkPart = 'ours' | 'base' | 'theirs';

/** Moves a block in progress on by one line (`m`: its marker match, if any): the section it is in, whether it ended. */
function stepInChunk(
  cur: ConflictChunk,
  part: ChunkPart,
  ref: LineRef,
  m: RegExpExecArray | null,
): { part: ChunkPart; done: boolean } {
  if (m?.[2] && part === 'ours') {
    cur.markers.push(ref);
    return { part: 'base', done: false };
  }
  if (m?.[3] && part !== 'theirs') {
    cur.markers.push(ref);
    return { part: 'theirs', done: false };
  }
  if (m?.[4] && part === 'theirs') {
    cur.markers.push(ref);
    return { part, done: true };
  }
  if (part === 'ours') cur.ours.push(ref);
  else if (part === 'theirs') cur.theirs.push(ref);
  return { part, done: false };
}

/**
 * Conflict blocks of `diff` (its lines read in order, across hunks); an unterminated block is not one. Same rules as
 * the backend.
 */
export function conflictChunks(diff: Pick<FileDiff, 'hunks'> | null): ConflictChunk[] {
  const chunks: ConflictChunk[] = [];
  if (!diff) return chunks;
  let cur: ConflictChunk | null = null;
  let part: ChunkPart = 'ours';
  diff.hunks.forEach((h, hunkIndex) => {
    h.lines.forEach((l, lineIndex) => {
      if (l.kind === 'noeol') return;
      const ref = { hunkIndex, lineIndex };
      const m = MARKER_KIND.exec(l.text.replace(/\r$/, ''));
      if (cur) {
        const next = stepInChunk(cur, part, ref, m);
        part = next.part;
        if (next.done) {
          chunks.push(cur);
          cur = null;
        }
      } else if (m?.[1]) {
        cur = { index: chunks.length, start: ref, ours: [], theirs: [], markers: [ref] };
        part = 'ours';
      }
    });
  });
  return chunks;
}
