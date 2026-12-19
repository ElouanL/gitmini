// Wording of `op-banner-progress`: one text per situation, according to 07 (rebase) and 09 (cherry-pick / revert).
// Merges according to 03/06.
import type { RepoOpState } from '../../ipc/types';
import { t, tp } from '$i18n/index';

const SEP = ' — ';

export function shortSha(oid: string | null): string {
  return oid ? oid.slice(0, 7) : '';
}

function stripHeads(ref: string): string {
  return ref.replace(/^refs\/heads\//, '');
}

function branchName(headName: string | null, fallback: string | null): string {
  if (headName) return stripHeads(headName);
  return fallback ?? t('banner.detachedHead');
}

function commitRef(st: RepoOpState): string {
  if (!st.stoppedAt) return t('banner.currentCommit');
  const sha = shortSha(st.stoppedAt);
  if (!st.currentSummary) return t('banner.commitRef.noSummary', { sha });
  return t('banner.commitRef', { sha, summary: st.currentSummary });
}

/** `3/7`; `null` if `total` is unknown ("step omitted"). */
function stepText(st: RepoOpState): string | null {
  return st.step !== null && st.total !== null ? `${st.step}/${st.total}` : null;
}

/** The parts that exist (a step can be unknown), joined by the separator. */
function joinParts(...parts: (string | null)[]): string {
  return parts.filter(Boolean).join(SEP);
}

/** Ending of a rebase / cherry-pick / revert text while conflicts are settled; `null` in any other phase. */
function conflictTail(st: RepoOpState): string | null {
  if (st.phase !== 'conflict') return null;
  const conflicts = st.conflictedPaths.length;
  if (conflicts === 0) return t('banner.resolved');
  return [t('banner.conflictAt', { commit: commitRef(st) }), tp('banner.filesInConflict', conflicts)].join(SEP);
}

function rebaseLabel(st: RepoOpState, currentBranch: string | null): string {
  const head = branchName(st.headName, currentBranch);
  const onto = st.ontoLabel ?? (st.onto ? shortSha(st.onto) : null);
  const base = onto ? t('banner.rebase', { head, onto }) : t('banner.rebase.noOnto', { head });
  const step = stepText(st);
  if (st.phase === 'running') return `${joinParts(base, step)}…`;
  const commit = commitRef(st);
  const stopped =
    st.stopReason === 'empty' ? t('banner.rebase.empty', { commit }) : t('banner.rebase.blocked', { commit });
  return joinParts(base, step, conflictTail(st) ?? stopped);
}

function mergeLabel(st: RepoOpState, currentBranch: string | null): string {
  const head = currentBranch ?? branchName(st.headName, null);
  const base = st.incoming
    ? t('banner.merge', { incoming: stripHeads(st.incoming), head })
    : t('banner.merge.noIncoming', { head });
  if (st.phase === 'running') return `${base}${t('banner.running')}`;
  const conflicts = st.conflictedPaths.length;
  return [base, conflicts > 0 ? tp('banner.mergeConflict', conflicts) : t('banner.resolved.merge')].join(SEP);
}

function pickLabel(st: RepoOpState): string {
  if (st.stopReason === 'stale') return t('banner.stale');
  const base = t(st.kind === 'cherry-pick' ? 'banner.cherry-pick' : 'banner.revert');
  const step = stepText(st);
  if (st.phase === 'running') return `${joinParts(base, step)}…`;
  const commit = commitRef(st);
  const stopped =
    st.stopReason === 'empty' ? t('banner.pick.empty', { commit }) : t('banner.pick.blocked', { commit });
  return joinParts(base, step, conflictTail(st) ?? stopped);
}

/** Banner text for the `st` state. `currentBranch` = branch of HEAD. */
export function bannerLabel(st: RepoOpState, currentBranch: string | null = null): string {
  switch (st.kind) {
    case 'am':
      return t('banner.am');
    case 'rebase':
      return rebaseLabel(st, currentBranch);
    case 'merge':
      return mergeLabel(st, currentBranch);
    case 'cherry-pick':
    case 'revert':
      return pickLabel(st);
  }
}

/** Buttons proposed by the banner (03 + 07 + 09). */
export function bannerButtons(st: RepoOpState): { continue: boolean; skip: boolean; abort: boolean } {
  switch (st.kind) {
    case 'am':
      return { continue: false, skip: false, abort: true };
    case 'merge':
      return { continue: true, skip: false, abort: true };
    case 'rebase':
      return { continue: st.stopReason !== 'empty', skip: true, abort: true };
    case 'cherry-pick':
    case 'revert':
      return {
        continue: st.stopReason !== 'empty' && st.stopReason !== 'stale',
        skip: st.stopReason !== 'stale',
        abort: true,
      };
  }
}
