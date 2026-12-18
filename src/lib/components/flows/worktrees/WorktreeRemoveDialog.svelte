<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { op, refs, repo, runWrite } = captureStores();
  // `worktree-remove-dialog`: confirms the removal of a linked worktree. Nothing is forced: its changed files are first
  // saved to a stash (the folder is then deleted, ignored files included), so no uncommitted work is lost.
  import { onMount } from 'svelte';
  import { t, tp } from '$i18n/index';
  import DialogShell from '$lib/components/dialogs-base/DialogShell.svelte';
  import type { DialogProps } from '$lib/dialogs/registry';
  import { commands } from '$lib/ipc/commands';
  import { repo as tabs } from '$lib/stores/repo.svelte';
  import { reportError } from '$lib/errors/report';
  import { toast } from '$lib/stores/toast.svelte';
  import { removeRefusal } from './worktree-logic';

  interface Props extends DialogProps<boolean> {
    /** Root of the worktree, as the list gives it. */
    path: string;
  }

  let { path, close }: Props = $props();

  const worktree = $derived(refs.worktrees.find((w) => w.path === path) ?? null);
  const name = $derived(worktree?.name ?? path);
  /** `null` while asking, then how many files have changes (the backend decides again when it runs). */
  let dirty = $state<number | null>(null);
  /** Files in that worktree's Recovery list: it lives in the worktree's own git folder and goes with it. */
  let discarded = $state(0);
  let busy = $state(false);
  let error = $state<string | null>(null);

  const canSubmit = $derived(!busy && !op.busy && dirty !== null);

  onMount(() => {
    const repoId = repo.id;
    if (repoId === null) return;
    commands
      .worktreeChanges({ repoId, paths: [path] })
      .then((got) => {
        const found = got.find((c) => c.path === path);
        dirty = found?.files ?? 0;
        discarded = found?.discarded ?? 0;
      })
      // Unknown: ask the backend, which refuses a worktree with changes unless told to stash them.
      .catch((e) => {
        reportError(e, { repoId, command: 'worktree_changes', quiet: true });
        dirty = 0;
      });
  });

  async function submit(): Promise<void> {
    const repoId = repo.id;
    if (repoId === null || !canSubmit) return;
    const stashChanges = (dirty ?? 0) > 0;
    busy = true;
    error = null;
    const res = await runWrite(t('worktrees.op.remove'), () => commands.worktreeRemove({ repoId, path, stashChanges }), {
      command: 'worktree_remove',
      onError: (e) => {
        // It changed after the check: show the count and ask again, now that the stash is part of the offer.
        if (e.code === 'DIRTY_WORKTREE') {
          dirty = Number(e.details?.files ?? 1);
          return true;
        }
        if (e.details?.stashed === true) {
          toast.info(t('worktrees.toast.removeStashedFailed', { name }));
          void refs.reloadStashes();
          return false;
        }
        const message = removeRefusal(e);
        if (message !== null) {
          error = message;
          if (e.code === 'NOT_FOUND') void refs.reloadWorktrees();
          return true;
        }
        return false;
      },
    });
    busy = false;
    if (!res.ok) return;
    close(true);
    // A tab that was open on it has nothing left to show.
    const tab = tabs.tabs.find((owner) => owner.info?.workdir === path);
    if (tab) void tabs.close(tab);
    void refs.reloadWorktrees();
    if (res.value.stashed) void refs.reloadStashes();
    toast.success(t(res.value.stashed ? 'worktrees.toast.removedStashed' : 'worktrees.toast.removed', { name }));
  }
</script>

<DialogShell testid="worktree-remove-dialog" title={t('worktrees.remove.title', { name })} danger width={480} onclose={() => close()} onsubmit={() => void submit()}>
  <p class="body" data-testid="worktree-remove-body">{t('worktrees.remove.body', { path })}</p>
  {#if worktree?.head.branch}
    <p class="muted note">{t('worktrees.remove.branchKept', { branch: worktree.head.branch })}</p>
  {/if}
  {#if dirty === null}
    <p class="muted note" role="status" data-testid="worktree-remove-checking">{t('worktrees.remove.checking')}</p>
  {:else if dirty > 0}
    <p class="warn" role="status" data-testid="worktree-remove-dirty">{tp('worktrees.remove.dirty', dirty)}</p>
  {/if}
  {#if discarded > 0}
    <p class="warn" role="status" data-testid="worktree-remove-discarded">{tp('worktrees.remove.discarded', discarded)}</p>
  {/if}
  {#if error}<div class="field-error" role="alert" data-testid="worktree-remove-error">{error}</div>{/if}

  {#snippet footer()}
    <button type="button" class="btn" data-testid="worktree-remove-cancel-btn" onclick={() => close()}>{t('worktrees.remove.cancel')}</button>
    <button type="button" class="btn btn-danger" data-testid="worktree-remove-submit-btn" data-autofocus disabled={!canSubmit} onclick={() => void submit()}>
      {t((dirty ?? 0) > 0 ? 'worktrees.remove.submitStash' : 'worktrees.remove.submit')}
    </button>
  {/snippet}
</DialogShell>

<style>
  .body,
  .note,
  .warn {
    margin: 0 0 8px;
    overflow-wrap: anywhere;
  }
  .note {
    font-size: 12px;
  }
  .warn {
    color: var(--warn);
  }
</style>
