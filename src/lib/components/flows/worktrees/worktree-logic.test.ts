import { describe, expect, it } from 'vitest';
import { makeMainWorktree, makeWorktree } from '$lib/test/fixtures';
import type { AppError } from '$lib/ipc/types';
import '$lib/register-core';
import {
  addRefusal, baseName, defaultWorktreePath, isAbsolutePath, joinPath, parentDir, pathProblem, removeRefusal, slug, staleWorktrees,
} from './worktree-logic';

const err = (code: AppError['code'], details: Record<string, unknown>, message = 'm'): AppError => ({ code, message, details }) as AppError;

describe('paths', () => {
  it('splits and joins with whichever separator the path already uses', () => {
    expect(baseName('/Users/me/dev/app/')).toBe('app');
    expect(baseName('C:\\dev\\app')).toBe('app');
    expect(parentDir('/Users/me/dev/app')).toBe('/Users/me/dev');
    expect(parentDir('/app')).toBe('/');
    expect(parentDir('C:\\dev\\app')).toBe('C:\\dev');
    expect(parentDir('C:\\app')).toBe('C:\\');
    expect(parentDir('app')).toBe('');
    expect(joinPath('/a/b/', 'c')).toBe('/a/b/c');
    expect(joinPath('C:\\a', 'c')).toBe('C:\\a\\c');
  });

  it('turns a branch name into one folder name', () => {
    expect(slug('feature/login')).toBe('feature-login');
    expect(slug('fix//a b')).toBe('fix-a-b');
    expect(slug('-weird-')).toBe('weird');
    expect(slug('')).toBe('');
  });

  it('puts a new worktree next to the main one, named after it and the branch', () => {
    expect(defaultWorktreePath('/Users/me/dev/app', 'feature/login')).toBe('/Users/me/dev/app-feature-login');
    expect(defaultWorktreePath('/Users/me/dev/app', '')).toBe('/Users/me/dev/app');
    expect(defaultWorktreePath('C:\\dev\\app', 'fix')).toBe('C:\\dev\\app-fix');
    expect(defaultWorktreePath('app', 'x')).toBe('');
  });

  it('wants an absolute folder', () => {
    for (const ok of ['/a', 'C:\\a', 'C:/a', '\\\\server\\share']) expect(isAbsolutePath(ok)).toBe(true);
    for (const bad of ['a', './a', '../a', '~/a']) expect(isAbsolutePath(bad)).toBe(false);
    expect(pathProblem('  ')).toBe('empty');
    expect(pathProblem('rel/dir')).toBe('relative');
    expect(pathProblem(' /abs ')).toBeNull();
  });
});

describe('refusals', () => {
  it('says which field a creation refusal belongs to', () => {
    expect(addRefusal(err('ALREADY_EXISTS', { what: 'path', reason: 'not-empty', path: '/p' }))).toMatchObject({ field: 'path', message: '/p already exists and is not an empty folder.' });
    expect(addRefusal(err('ALREADY_EXISTS', { what: 'path', reason: 'worktree', path: '/p' }))?.message).toBe('/p is already a worktree of this repository.');
    expect(addRefusal(err('INVALID_ARGUMENT', { field: 'path', reason: 'inside-git-dir' }))?.field).toBe('path');
    expect(addRefusal(err('INVALID_ARGUMENT', { field: 'name', reason: 'checked-out-elsewhere', path: '/other', name: 'topic' }))).toMatchObject({
      field: 'branch', message: 'The branch "topic" is checked out in /other.',
    });
    expect(addRefusal(err('ALREADY_EXISTS', { what: 'branch' }))).toBeNull();
    expect(addRefusal(err('GIT_FAILED', {}))).toBeNull();
  });

  it('explains each way a removal is refused, and leaves other errors to the generic routing', () => {
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'main' }))).toMatch(/main worktree/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'current' }))).toMatch(/open in this tab/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'locked' }))).toMatch(/locked/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'locked', lockReason: 'usb' }))).toMatch(/\(usb\)/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'missing' }))).toMatch(/clean up/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'operation' }))).toMatch(/in progress/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'operation', op: 'bisect' }))).toMatch(/git bisect reset/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'submodules' }))).toMatch(/submodules/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'contains-worktree', inner: '/w/outer/inner' }))).toMatch(/\/w\/outer\/inner/);
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'unreachable-head', oid: 'abcdef0123456789' }))).toMatch(/abcdef0/);
    expect(removeRefusal(err('NOT_FOUND', { what: 'worktree' }))).toMatch(/no longer exists/);
    expect(removeRefusal(err('NOT_FOUND', { what: 'ref' }))).toBeNull();
    expect(removeRefusal(err('INVALID_ARGUMENT', { reason: 'something-new' }))).toBeNull();
    expect(removeRefusal(err('GIT_FAILED', {}))).toBeNull();
  });

  it('only counts gone, unlocked, linked worktrees as stale', () => {
    const list = [
      makeMainWorktree(),
      makeWorktree({ path: '/a', missing: true }),
      makeWorktree({ path: '/b', missing: true, locked: '' }),
      makeWorktree({ path: '/c' }),
    ];
    expect(staleWorktrees(list).map((w) => w.path)).toEqual(['/a']);
  });
});
