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

/** What a `worktree_add` refusal says, for the field it concerns; `null` for an error that is not one of them. */
export function addRefusal(e: AppError): { field: 'path' | 'branch'; message: string } | null {
  const reason = typeof e.details?.reason === 'string' ? e.details.reason : '';
  const path = typeof e.details?.path === 'string' ? e.details.path : '';
  if (e.code === 'ALREADY_EXISTS' && e.details?.what === 'path') {
    return {
      field: 'path',
      message: reason === 'worktree' ? t('worktrees.add.error.path.worktree', { path }) : t('worktrees.add.error.path.exists', { path }),
    };
  }
  if (e.code !== 'INVALID_ARGUMENT') return null;
  if (e.details?.field === 'path') {
    if (reason === 'inside-git-dir') return { field: 'path', message: t('worktrees.add.error.path.insideGit') };
    if (reason === 'relative') return { field: 'path', message: t('worktrees.add.error.path.relative') };
  }
  if (reason === 'checked-out-elsewhere') {
    return { field: 'branch', message: t('worktrees.add.error.heldElsewhere', { name: String(e.details?.name ?? ''), path }) };
  }
  return null;
}

/** What a `worktree_remove` refusal says; `null` for an error that is not one of them (git's own message then shows). */
export function removeRefusal(e: AppError): string | null {
  if (e.code !== 'INVALID_ARGUMENT' && e.code !== 'NOT_FOUND') return null;
  if (e.code === 'NOT_FOUND') return e.details?.what === 'worktree' ? t('worktrees.remove.error.gone') : null;
  switch (e.details?.reason) {
    case 'main': return t('worktrees.remove.error.main');
    case 'current': return t('worktrees.remove.error.current');
    case 'locked': {
      const reason = typeof e.details?.lockReason === 'string' ? e.details.lockReason : '';
      return reason ? t('worktrees.remove.error.lockedReason', { reason }) : t('worktrees.remove.error.locked');
    }
    case 'missing': return t('worktrees.remove.error.missing');
    case 'operation': return e.details?.op === 'bisect' ? t('worktrees.remove.error.bisect') : t('worktrees.remove.error.operation');
    case 'submodules': return t('worktrees.remove.error.submodules');
    case 'contains-worktree': return t('worktrees.remove.error.containsWorktree', { inner: String(e.details?.inner ?? '') });
    case 'unreachable-head': return t('worktrees.remove.error.unreachableHead', { sha: String(e.details?.oid ?? '').slice(0, 7) });
    default: return null;
  }
}

/** The entries `worktree_prune` would forget: folder (or its `.git` file) gone, not locked (a locked one may just be on an unplugged drive). */
export function staleWorktrees(list: readonly WorktreeInfo[]): WorktreeInfo[] {
  return list.filter((w) => w.missing && w.locked === null && !w.isMain);
}
