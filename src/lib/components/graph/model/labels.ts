// refs labels of a line (04 "refs Tags"): remote local grouping, sorting, overflowing "+n". Pure.
import type { RefLabel } from '$lib/ipc/types';

export interface PillPart {
  /** `RefLabel.fullRef` (`data-ref`). */
  ref: string;
  kind: RefLabel['kind'];
  /** Text displayed. */
  text: string;
  isHead: boolean;
  /** Target and source of drag and drop: local and remote branches only. */
  branch: boolean;
}

export interface Pill {
  /** 1 part, or 2 (local and then remote) for a merged label `main ⇅ origin`. */
  parts: PillPart[];
  merged: boolean;
  /** One of the parts is the current branch (or HEAD detached). */
  isHead: boolean;
}

export interface LabelLayout {
  /** Displayed labels (1 at most: the first; the others open as a list over the row when the badge is hovered). */
  shown: Pill[];
  /** Every label, in display order (HEAD, local with its upstream, remote, tags): what the list over the row shows. */
  all: Pill[];
  /** Number of masked labels (badge `+n`). */
  hidden: number;
  /** Complete list, one per line (ticket of badge). */
  tooltip: string;
}

/** Labels shown on the row itself; the others open as a list over it. */
const MAX_SHOWN_PILLS = 1;

/** Name of the `<remote>/<name>` remote branch of a `refs/remotes/<remote>/<name>` ref. */
export function remoteShortName(fullRef: string): string {
  return fullRef.startsWith('refs/remotes/') ? fullRef.slice('refs/remotes/'.length) : fullRef;
}

function part(l: RefLabel, text = l.name): PillPart {
  return { ref: l.fullRef, kind: l.kind, text, isHead: l.isHead, branch: l.kind === "local" || l.kind === 'remote' };
}

/** The remote name when `r` is `<remote>/<local>` with a slash-free remote name, otherwise `null`. */
function remoteOf(r: RefLabel, local: string): string | null {
  const suffix = `/${local}`;
  if (!r.name.endsWith(suffix) || r.name.length <= suffix.length) return null;
  const remote = r.name.slice(0, -suffix.length);
  return remote.includes('/') ? null : remote;
}

/** The remote branch that goes with the local branch `l`: its upstream when known, otherwise `<remote>/<l>`. */
function findMate(l: RefLabel, remotes: readonly RefLabel[], used: ReadonlySet<RefLabel>, upstream: string | null) {
  const matches = (r: RefLabel): boolean => (upstream !== null ? r.name === upstream : remoteOf(r, l.name) !== null);
  return remotes.find((r) => !used.has(r) && matches(r));
}

/**
 * @param upstreamOf the short name of the upstream of a local branch (`origin/main`), if known; otherwise the remote
 * branch of the same name (`origin/<local>`) is used.
 */
export function layoutLabels(
  refs: readonly RefLabel[],
  upstreamOf: (local: string) => string | null = () => null,
): LabelLayout {
  // `origin/HEAD` is only a symbolic alias: it is not displayed.
  const visible = refs.filter((r) => !(r.kind === 'remote' && r.fullRef.endsWith('/HEAD')));
  const heads = visible.filter((r) => r.kind === 'head');
  const locals = visible.filter((r) => r.kind === "local").sort((a, b) => Number(b.isHead) - Number(a.isHead));
  const remotes = visible.filter((r) => r.kind === 'remote');
  const tags = visible.filter((r) => r.kind === 'tag');

  const pills: Pill[] = heads.map((h) => ({ parts: [part(h, "HEAD (detached)")], merged: false, isHead: true }));
  const used = new Set<RefLabel>();
  for (const l of locals) {
    const mate = findMate(l, remotes, used, upstreamOf(l.name));
    if (mate) {
      used.add(mate);
      const remoteName = mate.name.slice(0, mate.name.length - l.name.length - 1);
      pills.push({ parts: [part(l), part(mate, remoteName || mate.name)], merged: true, isHead: l.isHead });
    } else pills.push({ parts: [part(l)], merged: false, isHead: l.isHead });
  }
  for (const r of remotes) if (!used.has(r)) pills.push({ parts: [part(r)], merged: false, isHead: false });
  for (const t of tags) pills.push({ parts: [part(t)], merged: false, isHead: false });

  const label = (p: Pill) => (p.merged ? `${p.parts[0]!.text} ⇅ ${p.parts[1]!.text}` : p.parts[0]!.text);
  return {
    shown: pills.slice(0, MAX_SHOWN_PILLS),
    all: pills,
    hidden: Math.max(0, pills.length - MAX_SHOWN_PILLS),
    tooltip: pills.map((p) => (p.isHead ? `HEAD → ${label(p)}` : label(p))).join('\n'),
  };
}
