<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { op, refs, repo, runWrite } = captureStores();
  // `worktree-prune-dialog`: forgets the worktrees git still lists although their folder is gone (a locked one is kept).
  // Only git's record goes; branches and commits stay. The list shown is the one the backend will act on.
  import { t, tp } from '$i18n/index';
  import DialogShell from '$lib/components/dialogs-base/DialogShell.svelte';
  import type { DialogProps } from '$lib/dialogs/registry';
  import { commands } from '$lib/ipc/commands';
  import { toast } from '$lib/stores/toast.svelte';
  import { staleWorktrees } from './worktree-logic';

  let { close }: DialogProps<boolean> = $props();

  const stale = $derived(staleWorktrees(refs.worktrees));
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(): Promise<void> {
    const repoId = repo.id;
    if (repoId === null || busy || op.busy || stale.length === 0) return;
    busy = true;
    error = null;
    const res = await runWrite(t('worktrees.op.prune'), () => commands.worktreePrune({ repoId }), {
      command: 'worktree_prune',
      onError: (e) => {
        if (e.details?.reason === 'unreachable-head') {
          error = e.message;
          return true;
        }
        return false;
      },
    });
    busy = false;
    if (!res.ok) return;
    close(true);
    void refs.reloadWorktrees();
    toast.success(tp('worktrees.toast.pruned', res.value.pruned.length));
  }
</script>

<DialogShell testid="worktree-prune-dialog" title={t('worktrees.prune.title')} danger width={480} onclose={() => close()} onsubmit={() => void submit()}>
  {#if stale.length === 0}
    <p class="muted" data-testid="worktree-prune-none">{t('worktrees.prune.none')}</p>
  {:else}
    <p class="body">{tp('worktrees.prune.body', stale.length)}</p>
    <ul class="list" data-testid="worktree-prune-list">
      {#each stale as w (w.path)}<li class="truncate" title={w.path}><strong>{w.name}</strong> <span class="muted">{w.path}</span></li>{/each}
    </ul>
    <p class="muted note">{t('worktrees.prune.unplugged')}</p>
  {/if}
  {#if error}<div class="field-error" role="alert" data-testid="worktree-prune-error">{error}</div>{/if}

  {#snippet footer()}
    <button type="button" class="btn" data-testid="worktree-prune-cancel-btn" onclick={() => close()}>{t('worktrees.prune.cancel')}</button>
    <button type="button" class="btn btn-danger" data-testid="worktree-prune-submit-btn" data-autofocus disabled={busy || op.busy || stale.length === 0} onclick={() => void submit()}>
      {t('worktrees.prune.submit')}
    </button>
  {/snippet}
</DialogShell>

<style>
  .body,
  .note {
    margin: 0 0 8px;
  }
  .note {
    font-size: 12px;
  }
  .list {
    margin: 0 0 8px;
    padding-left: 18px;
    font-size: 12px;
  }
</style>
