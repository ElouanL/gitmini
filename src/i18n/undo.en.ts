// Undo, reflog and guard strings (11). `undo.action|running|done|reason.*` keys are defined by the base.
export default {
  'undo.confirm.title': "Undo the last operation",
  'undo.confirm.confirm': "Undo operation",
  'undo.confirm.cancel': 'Close',
  'undo.confirm.fallback': "Undo: {label}.",
  "undo.confirm.description.commit": "Undo commit \"{summary}\"; changes remain staged.",
  "undo.confirm.description.commit.noSummary": "Undo the last commit; changes remain staged.",
  "undo.confirm.description.amend":
    "Return to the commit before the amend ({sha}); changes added by the amend remain staged.",
  "undo.confirm.description.amend.noSha":
    "Return to the commit before the amend; changes added by the amend remain staged.",
  "undo.confirm.description.merge":
    "Cancel {incoming} merge in {branch}; {branch} returns to {sha}. Your local changes are saved.",
  "undo.confirm.description.merge.noIncoming":
    "Canceling the merge in {branch}; {branch} returns to {sha}. Your local changes are saved.",
  "undo.confirm.description.rebase": "Cancel rebase from {branch}; {branch} returns to {sha}.",
  "undo.confirm.description.pick.one": "Cancel {kind} from a commit; {branch} returns to {sha}.",
  "undo.confirm.description.pick.other": "Cancel {kind} {n} commits; {branch} returns to {sha}.",
  "undo.confirm.description.pull":
    "Cancel pull; {branch} returns to {sha}. Remote commits remain available in {upstream}.",
  "undo.confirm.description.pull.noUpstream":
    "Cancel pull; {branch} returns to {sha}. Remote commits remains available in the remote branch.",
  "undo.confirm.description.branch-delete": "Restore the {branch} branch on {sha} (without its upstream).",
  "undo.confirm.description.tag-delete": "Restore the {tag} tag (local only).",
  "undo.confirm.description.stash-drop": "Restore the stash \"{message}\" to stash@{0}.",
  "undo.confirm.description.reset-soft": "Cancel reset of {branch}; {branch} returns to {sha}. The index is kept.",
  "undo.confirm.description.reset-mixed":
    "Cancel reset of {branch}; {branch} returns to {sha} and the index is restored. Working files are kept.",
  "undo.confirm.description.reset-keep":
    "Cancel reset of {branch}; {branch} returns to {sha}. Your local changes are preserved.",
  'undo.kind.cherry-pick': "cherry-pick",
  'undo.kind.revert': 'revert',

  'reflog.title': 'Reflog',
  'reflog.close': 'Close reflog',
  'reflog.ref': 'Reference',
  'reflog.ref.head': 'HEAD',
  'reflog.empty': 'No reflog entries.',
  'reflog.loading': 'Loading...',
  'reflog.error': "Could not read the reflog.",
  'reflog.createBranch': 'Create a branch here...',
  'reflog.checkout': "Checkout (detached HEAD)",

  'safety.lfs':
    "This repository uses Git LFS. A gitmini clone does not download LFS files: run " +
    "\"git lfs pull\" in a terminal. Without git-lfs installed, these files remain pointers.",
} satisfies Record<string, string>;
