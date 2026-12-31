// Strings of the "rebase" stream (07): rebase simple, interactive rebase, actions of the operating banner.
export default {
  //
  'rebase.op.start': 'Rebase',
  'rebase.op.interactive': 'Interactive rebase',
  'rebase.op.squash': 'Squash commits',
  'rebase.op.continue': 'Rebase: continue',
  'rebase.op.skip': "Rebase: skip",

  'rebase.drag.label': "Rebase the dragged branch",

  // - - - Menu entries
  'rebase.menu.rebaseOntoBranch': "Rebase {head} on {name}",
  'rebase.menu.rebaseOntoCommit': "Rebase {head} on this commit",
  'rebase.menu.interactiveOnto': "Interactive rebase of \"{head}\" on \"{name}\"...",
  'rebase.menu.interactiveFrom': 'Interactive rebase from here...',
  'rebase.menu.squash.one': 'Squash {n} commit...',
  'rebase.menu.squash.other': 'Squash {n} commits...',

  // ── Dialogue de rebase simple
  'rebase.confirm.title': 'Rebase',
  'rebase.confirm.loading': 'Analysis of branches...',
  'rebase.confirm.replay.one': "{n} commit of \"{branch}\" will be replayed on \"{target}\" ({sha})",
  'rebase.confirm.replay.other': "{n} commits of \"{branch}\" will be replayed on \"{target}\" ({sha})",
  'rebase.confirm.nothing': "\"{branch}\" already contains \"{target}\": nothing to rebase.",
  'rebase.confirm.advance': "\"{branch}\" will be advanced to \"{target}\" (no replayed commit).",
  'rebase.confirm.more.one': "and {n} other",
  'rebase.confirm.more.other': "and {n} other",
  'rebase.confirm.pushedCommit': 'Already pushed',
  'rebase.confirm.checkoutNotice': "HEAD will switch to \"{branch}\".",
  'rebase.confirm.mergesNotice.one': "{n} merge commit will be linearized.",
  'rebase.confirm.mergesNotice.other': "{n} merge commits will be linearized.",
  'rebase.confirm.pushedWarning.one':
    "{n} commit in this range is already on {remote}. A force push " +
    "(with lease) will be required and may affect your collaborators.",
  'rebase.confirm.pushedWarning.other':
    "{n} commits in this range are already on {remote}. A force push " +
    "(with lease) will be required and may affect your collaborators.",
  'rebase.confirm.remoteGeneric': 'a remote',
  'rebase.confirm.defaultBranch': "I want to rebase the default branch \"{branch}\"",
  'rebase.confirm.autostash': 'Autostash: Set aside my changes during the rebase',
  'rebase.confirm.confirm': 'Rebase',
  'rebase.confirm.close': 'Close',
  'rebase.confirm.cancel': 'Cancel',
  'rebase.confirm.retryAutostash': 'Relaunch with autostash',
  'rebase.confirm.dirty.one': "{n} modified file prevents rebase. Relaunch with autostash?",
  'rebase.confirm.dirty.other': "{n} modified files prevent rebase. Relaunch with autostash?",
  'rebase.confirm.dirty.none': "Tracked changes prevent rebase. Retry with autostash?",
  'rebase.confirm.gone': "The reference \"{target}\" no longer exists.",
  'rebase.target.head': 'HEAD',

  // ── Retours
  'rebase.done.replayed.one': "{branch} rebased onto {target} ({n} commit)",
  'rebase.done.replayed.other': "{branch} rebased onto {target} ({n} commits)",
  'rebase.done.advanced': "{branch} advanced on {target}",
  'rebase.done.plain': "{branch} rebased onto {target}",
  'rebase.cancelled.start': "Rebase interrupted: the repository returned to its previous state.",
  'rebase.cancelled.step': "Stopping step: the rebase stays on pause.",
  'rebase.autostashKept': "Your changes have been stored in a stash (stash@{0}).",

  // ── Rebase interactif
  'rebase.todo.title': 'Interactive rebase',
  'rebase.todo.subtitle.upstream': "commits {head} after {upstream}",
  'rebase.todo.subtitle.root': "of all commits of \"{head}\"",
  'rebase.todo.loading': 'Loading commits...',
  'rebase.todo.empty': 'No commit to rebase.',
  'rebase.todo.list': "Commits to replay, oldest first",
  'rebase.todo.dragHandle': "Move commit {sha}",
  'rebase.todo.actionLabel': "Action for the commit {sha}",
  'rebase.todo.action.pick': 'pick — keep',
  'rebase.todo.action.reword': "reword — edit message",
  'rebase.todo.action.squash': 'squash — merge (combined message)',
  'rebase.todo.action.fixup': 'fixup — merge (message ignored)',
  'rebase.todo.action.drop': 'drop — delete',
  'rebase.todo.message.reword': 'New message',
  'rebase.todo.message.group': 'Message from the merged commit',
  'rebase.todo.pushed': 'Already pushed',
  'rebase.todo.pushedWarning.one':
    "{n} commit in this range is already on a remote. A force push " +
    "(with lease) will be required and may affect your collaborators.",
  'rebase.todo.pushedWarning.other':
    "{n} commits in this range are already on a remote. A force push " +
    "(with lease) will be required and may affect your collaborators.",
  'rebase.todo.summary.base.one': "{before} commit → {after} commit",
  'rebase.todo.summary.base.other': "{before} commits → {after} commits",
  'rebase.todo.summary.dropped.one': "{n} deleted",
  'rebase.todo.summary.dropped.other': "{n} deleted",
  'rebase.todo.autostash': 'Autostash: Set aside my changes during the rebase',
  'rebase.todo.start': "Launch rebase",
  'rebase.todo.cancel': 'Cancel',
  'rebase.todo.done': "{branch} rewritten (interactive rebase)",

  'rebase.todo.error.all-dropped': "At least one commit must be kept.",
  'rebase.todo.error.first-is-squash': 'The first commit cannot be merged with a previous commit.',
  'rebase.todo.error.empty-message': 'The message of a reformulated commit cannot be empty.',
  'rebase.todo.error.detached': "The interactive rebase requires being on a branch.",
  'rebase.todo.error.merges': 'Range containing merges: not supported in v1.',
  'rebase.todo.error.notInHead': 'This commit does not belong to the current branch.',
  'rebase.todo.error.dirty': "Tracked changes prevent rebase: enable Autostash.",

  // ── Squash of selected commits
  'rebase.squash.title.one': 'Squash {n} commit',
  'rebase.squash.title.other': 'Squash {n} commits',
  'rebase.squash.message': 'Message of the resulting commit',
  'rebase.squash.confirm': 'Squash',
  'rebase.squash.rewriteNote.one': "{n} later commit will be rewritten as well.",
  'rebase.squash.rewriteNote.other': "{n} later commits will be rewritten as well.",
  'rebase.squash.pushedWarning.one':
    "{n} of these commits is already on a remote. A force push " +
    "(with lease) will be required and may affect your collaborators.",
  'rebase.squash.pushedWarning.other':
    "{n} of these commits are already on a remote. A force push " +
    "(with lease) will be required and may affect your collaborators.",
  'rebase.squash.stale': "The branch changed since the selection: nothing was squashed. Select the commits again.",
  'rebase.squash.loadFailed': 'Could not read the selected commits.',
  'rebase.squash.done.one': "{n} commit squashed",
  'rebase.squash.done.other': "{n} commits squashed into one",
  'rebase.squash.disabled.too-few': 'Select at least two commits.',
  'rebase.squash.disabled.not-consecutive': 'The selected commits must be consecutive.',
  'rebase.squash.disabled.merge': 'Squashing is not available when the range up to HEAD contains a merge commit.',
  'rebase.squash.disabled.not-in-head': 'The selected commits do not belong to the current branch.',
  'rebase.squash.disabled.detached': 'Squashing requires being on a branch.',

  // ── Edit the message of one commit (reword)
  'reword.menu': 'Edit message...',
  'reword.action': 'Edit the message of the selected commit',
  'reword.op': 'Edit commit message',
  'reword.title': 'Edit commit message',
  'reword.summary': 'Summary',
  'reword.description': 'Description',
  'reword.confirm': 'Save',
  'reword.unchanged': 'The message is unchanged.',
  'reword.rewriteNote.one': "{n} later commit will be rewritten as well.",
  'reword.rewriteNote.other': "{n} later commits will be rewritten as well.",
  'reword.pushedWarning.one':
    "{n} of the rewritten commits is already on a remote. A force " +
    "push (with lease) will be required and may affect your collaborators.",
  'reword.pushedWarning.other':
    "{n} of the rewritten commits are already on a remote. A force " +
    "push (with lease) will be required and may affect your collaborators.",
  'reword.stale': "The branch changed since the dialog opened: the message was not changed. Try again.",
  'reword.loadFailed': 'Could not read the commit.',
  'reword.done': 'Commit message updated',
  'reword.disabled.merge': 'Editing the message is not available when the range up to HEAD contains a merge commit.',
  'reword.disabled.not-in-head': "This commit is not on the current branch's history.",
} satisfies Record<string, string>;
