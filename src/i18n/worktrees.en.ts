// Worktree flows: creation, removal, cleanup of stale entries, and their menu entries.
export default {
  'worktrees.op.add': 'Create worktree',
  'worktrees.op.remove': 'Remove worktree',
  'worktrees.op.prune': 'Clean up worktrees',

  // - - - Menu entries
  'worktrees.menu.add': 'Check out in new worktree...',
  'worktrees.menu.open': 'Open in a new tab',
  'worktrees.menu.copyPath': 'Copy path',
  'worktrees.menu.remove': 'Remove worktree...',
  'worktrees.menu.prune': 'Clean up stale worktrees...',
  'worktrees.menu.lockedTitle': 'Locked: unlock it with `git worktree unlock` first',

  // - - - Creation
  'worktrees.add.title': 'New worktree',
  'worktrees.add.mode': 'Start from',
  'worktrees.add.mode.existing': 'An existing branch',
  'worktrees.add.mode.new': 'A new branch',
  'worktrees.add.branch': 'Branch',
  'worktrees.add.noFreeBranch': 'Every local branch is already checked out in a worktree.',
  'worktrees.add.name': 'New branch name',
  'worktrees.add.startPoint': 'Created from',
  'worktrees.add.startPoint.head': 'HEAD ({name})',
  'worktrees.add.startPoint.headDetached': 'HEAD (detached at {sha})',
  'worktrees.add.path': 'Folder',
  'worktrees.add.pathHint': 'Created if needed. Best kept outside this repository.',
  'worktrees.add.browse': 'Browse...',
  'worktrees.add.browseTitle': 'Choose where to put the worktree',
  'worktrees.add.cancel': 'Cancel',
  'worktrees.add.submit': 'Create worktree',
  'worktrees.add.error.path.empty': 'Enter the folder for the worktree.',
  'worktrees.add.error.path.relative': 'The folder must be an absolute path.',
  'worktrees.add.error.path.exists': '{path} already exists and is not an empty folder.',
  'worktrees.add.error.path.insideGit': 'The worktree cannot be created inside the .git folder.',
  'worktrees.add.error.path.worktree': '{path} is already a worktree of this repository.',
  'worktrees.add.error.heldElsewhere': 'The branch "{name}" is checked out in {path}.',
  'worktrees.add.gone': 'The branch "{name}" no longer exists.',
  'worktrees.toast.created': 'Worktree {name} created',

  // - - - Removal
  'worktrees.remove.title': 'Remove worktree "{name}"?',
  'worktrees.remove.body':
    'The folder {path} is deleted from disk, including files git ignores (build output, node_modules, .env).',
  'worktrees.remove.branchKept': 'The branch "{branch}" is kept.',
  'worktrees.remove.checking': 'Checking for changes...',
  'worktrees.remove.dirty.one': '1 file has changes. It is saved to a stash before the folder is removed.',
  'worktrees.remove.dirty.other': '{n} files have changes. They are saved to a stash before the folder is removed.',
  'worktrees.remove.discarded.one': 'Its Recovery list (1 discarded file) is deleted with the folder.',
  'worktrees.remove.discarded.other': 'Its Recovery list ({n} discarded files) is deleted with the folder.',
  'worktrees.remove.cancel': 'Cancel',
  'worktrees.remove.submit': 'Remove',
  'worktrees.remove.submitStash': 'Stash changes and remove',
  'worktrees.remove.error.main': 'The main worktree cannot be removed.',
  'worktrees.remove.error.current': 'This worktree is open in this tab: open another one to remove it.',
  'worktrees.remove.error.locked': 'This worktree is locked. Unlock it with `git worktree unlock` first.',
  'worktrees.remove.error.lockedReason':
    'This worktree is locked ({reason}). Unlock it with `git worktree unlock` first.',
  'worktrees.remove.error.missing': 'Its folder, or its .git file, is gone: clean up stale worktrees instead.',
  'worktrees.remove.error.operation': 'An operation is in progress there: finish or abort it first.',
  'worktrees.remove.error.bisect': 'A bisect is in progress there: run `git bisect reset` in that folder first.',
  'worktrees.remove.error.submodules':
    'This worktree has submodules, and git cannot remove a worktree ' +
    'that has some. Remove the folder yourself once its work is safe.',
  'worktrees.remove.error.containsWorktree':
    'Another worktree lives inside this folder ({inner}): remove that one first.',
  'worktrees.remove.error.unreachableHead':
    'It is on a detached commit ({sha}) that no branch or tag ' +
    'holds: create a branch there first, or the commit would be lost.',
  'worktrees.remove.error.gone': 'This worktree no longer exists.',
  'worktrees.toast.removed': 'Worktree {name} removed',
  'worktrees.toast.removedStashed': 'Worktree {name} removed. Its changes are in the stash.',
  'worktrees.toast.removeStashedFailed': 'Could not remove {name}, but its changes are saved in the stash.',

  // - - - Cleanup
  'worktrees.prune.title': 'Clean up stale worktrees?',
  'worktrees.prune.body.one':
    'Git still lists this worktree although its folder (or the .git file in ' +
    'it) is gone. Only that record is removed; the branch and its commits stay.',
  'worktrees.prune.body.other':
    'Git still lists these worktrees although their folders (or the .git file in ' +
    'them) are gone. Only those records are removed; the branches and their commits stay.',
  'worktrees.prune.unplugged':
    'A worktree on a drive that is only unplugged looks the same: plug ' +
    'the drive in first, or lock the worktree with `git worktree lock`.',
  'worktrees.prune.cancel': 'Cancel',
  'worktrees.prune.submit': 'Clean up',
  'worktrees.prune.none': 'There is nothing to clean up.',
  'worktrees.toast.pruned.one': '1 stale worktree cleaned up',
  'worktrees.toast.pruned.other': '{n} stale worktrees cleaned up',
};
