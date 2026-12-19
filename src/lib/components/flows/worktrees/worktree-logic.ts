// Pure rules of the worktree dialogs: where a new worktree goes by default, what the backend's refusals say.
import { t } from '$i18n/index';
import type { AppError, WorktreeInfo } from '$lib/ipc/types';

const SEPARATOR = /[\\/]+/;

/** Last component of a path (either separator), ignoring a trailing one. */
export function baseName(path: string): string {
  const parts = path.split(SEPARATOR).filter(Boolean);
  return parts[parts.length - 1] ?? '';
}

/** The folder that contains `path`, with the separator the path already uses. `''` when there is none. */
export function parentDir(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  const cut = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  if (cut < 0) return '';
  // `/repo` → `/`, `C:\repo` → `C:\`
  return cut === 0 || /^[A-Za-z]:$/.test(trimmed.slice(0, cut)) ? trimmed.slice(0, cut + 1) : trimmed.slice(0, cut);
}

export function joinPath(parent: string, name: string): string {
  if (!name) return parent;
  const sep = parent.includes('\\') && !parent.includes('/') ? '\\' : '/';
  return `${parent.replace(/[\\/]+$/, '')}${sep}${name}`;
}

/** `feature/login` → `feature-login`: a branch name as one folder name. */
export function slug(label: string): string {
  return label
    .replace(/[^A-Za-z0-9._-]+/g, '-')
    .replace(/-{2,}/g, '-')
    .replace(/^[-.]+|[-]+$/g, '');
}

/**
 * Where a worktree for `label` goes when nothing was chosen: next to the main worktree, named after it
 * (`~/dev/app` → `~/dev/app-feature-login`). Never inside the repository: its files would show up there as untracked.
 */
export function defaultWorktreePath(mainPath: string, label: string): string {
  const parent = parentDir(mainPath);
  const name = slug(label);
  if (parent === '') return '';
  return joinPath(parent, name ? `${baseName(mainPath)}-${name}` : baseName(mainPath));
}

/** The folder a worktree is created in must be absolute (POSIX, drive letter or UNC). */
export function isAbsolutePath(path: string): boolean {
  return /^(\/|[A-Za-z]:[\\/]|\\\\)/.test(path);
}

export function pathProblem(path: string): 'empty' | 'relative' | null {
  if (path.trim() === '') return 'empty';
  return isAbsolutePath(path.trim()) ? null : 'relative';
}

type Details = NonNullable<AppError['details']>;
type AddRefusal = { field: 'path' | 'branch'; message: string };

const textOf = (v: unknown): string => (typeof v === 'string' ? v : '');
/** A detail the backend sends as text, shown as it comes (`''` when absent). */
const shownOf = (v: unknown): string => String(v ?? '');

/** The refusal of a `worktree_add` whose argument was wrong, for the field it concerns. */
function invalidAddRefusal(details: Details): AddRefusal | null {
  const reason = textOf(details.reason);
  if (details.field === 'path') {
    if (reason === 'inside-git-dir') return { field: 'path', message: t('worktrees.add.error.path.insideGit') };
    if (reason === 'relative') return { field: 'path', message: t('worktrees.add.error.path.relative') };
  }
  if (reason === 'checked-out-elsewhere') {
    const name = shownOf(details.name);
    return { field: 'branch', message: t('worktrees.add.error.heldElsewhere', { name, path: textOf(details.path) }) };
  }
  return null;
}

/** What a `worktree_add` refusal says, for the field it concerns; `null` for an error that is not one of them. */
export function addRefusal(e: AppError): AddRefusal | null {
  const details = e.details ?? {};
  if (e.code === 'ALREADY_EXISTS') {
    if (details.what !== 'path') return null;
    const path = textOf(details.path);
    const key = details.reason === 'worktree' ? 'worktrees.add.error.path.worktree' : 'worktrees.add.error.path.exists';
    return { field: 'path', message: t(key, { path }) };
  }
  return e.code === 'INVALID_ARGUMENT' ? invalidAddRefusal(details) : null;
}

/** A locked worktree, with the reason it was locked for when there is one. */
function lockedRemoval(details: Details): string {
  const reason = textOf(details.lockReason);
  return reason ? t('worktrees.remove.error.lockedReason', { reason }) : t('worktrees.remove.error.locked');
}

/** The refusal of a `worktree_remove` whose argument was wrong, by the reason the backend gives. */
function invalidRemoveRefusal(details: Details): string | null {
  switch (details.reason) {
    case 'main':
      return t('worktrees.remove.error.main');
    case 'current':
      return t('worktrees.remove.error.current');
    case 'locked':
      return lockedRemoval(details);
    case 'missing':
      return t('worktrees.remove.error.missing');
    case 'operation':
      return t(details.op === 'bisect' ? 'worktrees.remove.error.bisect' : 'worktrees.remove.error.operation');
    case 'submodules':
      return t('worktrees.remove.error.submodules');
    case 'contains-worktree':
      return t('worktrees.remove.error.containsWorktree', { inner: shownOf(details.inner) });
    case 'unreachable-head':
      return t('worktrees.remove.error.unreachableHead', { sha: shownOf(details.oid).slice(0, 7) });
    default:
      return null;
  }
}

/**
 * What a `worktree_remove` refusal says; `null` for an error that is not one of them (git's own message then shows).
 */
export function removeRefusal(e: AppError): string | null {
  if (e.code === 'NOT_FOUND') return e.details?.what === 'worktree' ? t('worktrees.remove.error.gone') : null;
  return e.code === 'INVALID_ARGUMENT' ? invalidRemoveRefusal(e.details ?? {}) : null;
}

/**
 * The entries `worktree_prune` would forget: folder (or its `.git` file) gone, not locked (a locked one may just be
 * on an unplugged drive).
 */
export function staleWorktrees(list: readonly WorktreeInfo[]): WorktreeInfo[] {
  return list.filter((w) => w.missing && w.locked === null && !w.isMain);
}
