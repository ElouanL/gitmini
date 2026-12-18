<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { op, refs, repo, runWrite } = captureStores();
  // `worktree-add-dialog`: a new worktree on a free local branch or on a new branch. The folder follows the branch name (next
  // to the main worktree) until it is edited or chosen with "Browse...". Refusals the backend makes before running git
  // (`ALREADY_EXISTS` folder, folder inside `.git`, branch held elsewhere) are shown under the field they concern.
  import { untrack } from 'svelte';
  import { t } from '$i18n/index';
  import DialogShell from '$lib/components/dialogs-base/DialogShell.svelte';
  import type { DialogProps } from '$lib/dialogs/registry';
  import { commands, type WorktreeTarget } from '$lib/ipc/commands';
  import { pickFolder } from '$lib/ipc/dialog';
  import { repo as tabs } from '$lib/stores/repo.svelte';
  import { toast } from '$lib/stores/toast.svelte';
  import { fieldErrorMessage, normalizeBranchInput, problemMessage, validateBranchName } from '../branches/names';
  import { addRefusal, baseName, defaultWorktreePath, joinPath, pathProblem } from './worktree-logic';

  interface Props extends DialogProps<boolean> {
    /** Opens on "An existing branch" with this one chosen. */
    branch?: string;
    /** Opens on "A new branch" created from this ref or commit (default: HEAD). */
    startPoint?: string | null;
    /** Proposed name of the new branch. */
    name?: string;
  }

  let { branch: initialBranch, startPoint: initialStart = null, name: initialName = '', close }: Props = $props();

  type Mode = 'existing' | 'new';
  // Every local branch that no worktree has checked out (this one's HEAD included).
  const free = $derived(
    (refs.snapshot?.local ?? []).filter((b) => !b.isHead && refs.worktreeOfBranch(b.name) === null).map((b) => b.name),
  );
  // svelte-ignore state_referenced_locally
  let mode = $state<Mode>(initialBranch !== undefined ? 'existing' : 'new');
  // svelte-ignore state_referenced_locally
  let existing = $state(initialBranch ?? '');
  let name = $state(untrack(() => initialName));
  let startPoint = $state<string>(untrack(() => initialStart ?? ''));
  let path = $state('');
  let pathAuto = $state(true);
  let parent = $state<string | null>(null);
  let busy = $state(false);
  let error = $state<{ field: 'path' | 'name' | 'branch'; message: string } | null>(null);

  $effect(() => {
    if (mode === 'existing' && !free.includes(existing)) existing = free[0] ?? '';
  });

  const mainPath = $derived(refs.worktrees.find((w) => w.isMain)?.path ?? repo.info?.workdir ?? '');
  /** What names the folder: the branch the worktree is on. */
  const label = $derived(mode === 'existing' ? existing : name);
  $effect(() => {
    if (!pathAuto) return;
    path = parent !== null ? joinPath(parent, baseName(defaultWorktreePath(mainPath, label))) : defaultWorktreePath(mainPath, label);
  });

  const nameProblem = $derived(mode === 'new' ? validateBranchName(name) : null);
  const nameError = $derived(error?.field === 'name' ? error.message : nameProblem ? problemMessage(nameProblem) : null);
  const canSubmit = $derived(
    !busy && !op.busy && path.trim() !== '' && (mode === 'existing' ? existing !== '' : name !== '' && nameProblem === null),
  );
  const ids = { path: `wt-path-${Math.random().toString(36).slice(2, 8)}`, name: `wt-name-${Math.random().toString(36).slice(2, 8)}` };

  const startOptions = $derived([
    {
      value: '',
      label: repo.head?.detached
        ? t('worktrees.add.startPoint.headDetached', { sha: (repo.head.oid ?? '').slice(0, 7) })
        : t('worktrees.add.startPoint.head', { name: repo.head?.branch ?? 'HEAD' }),
    },
    ...(refs.snapshot?.local ?? []).map((b) => ({ value: b.name, label: b.name })),
    ...(refs.snapshot?.remote ?? []).map((b) => ({ value: `${b.remote}/${b.name}`, label: `${b.remote}/${b.name}` })),
  ]);
  // A start point that is not a listed ref (an oid) stays selectable.
  const startChoices = $derived(
    startPoint !== '' && !startOptions.some((o) => o.value === startPoint) ? [...startOptions, { value: startPoint, label: startPoint.slice(0, 12) }] : startOptions,
  );

  async function browse(): Promise<void> {
    const chosen = await pickFolder(t('worktrees.add.browseTitle'));
    if (!chosen) return;
    parent = chosen;
    pathAuto = true;
  }

  function onName(e: Event & { currentTarget: HTMLInputElement }): void {
    const el = e.currentTarget;
    const normalized = normalizeBranchInput(el.value);
    if (normalized !== el.value) el.value = normalized;
    name = normalized;
    if (error?.field !== 'path') error = null;
  }

  async function submit(): Promise<void> {
    const repoId = repo.id;
    if (repoId === null || !canSubmit) return;
    const folder = path.trim();
    const problem = pathProblem(folder);
    if (problem !== null) {
      error = { field: 'path', message: t(`worktrees.add.error.path.${problem}`) };
      return;
    }
    const target: WorktreeTarget =
      mode === 'existing' ? { kind: 'branch', name: existing } : { kind: 'new-branch', name, ...(startPoint !== '' ? { startPoint } : {}) };
    busy = true;
    error = null;
    const res = await runWrite(t('worktrees.op.add'), () => commands.worktreeAdd({ repoId, path: folder, target }), {
      command: 'worktree_add',
      onError: (e) => {
        const refusal = addRefusal(e);
        if (refusal) {
          error = { field: refusal.field === 'branch' ? (mode === 'new' ? 'name' : 'branch') : 'path', message: refusal.message };
          return true;
        }
        if (e.code === 'ALREADY_EXISTS' && e.details?.what === 'branch') {
          error = { field: 'name', message: e.message };
          return true;
        }
        const field = fieldErrorMessage(e, ['name', 'startPoint']);
        if (field !== null) {
          error = { field: 'name', message: field };
          return true;
        }
        if (e.code === 'NOT_FOUND' && e.details?.what === 'ref') {
          toast.info(t('worktrees.add.gone', { name: String(e.details.name ?? existing) }));
          void refs.reloadRefs();
          close();
          return true;
        }
        return false;
      },
    });
    busy = false;
    if (!res.ok) return;
    close(true);
    void refs.reloadWorktrees();
    toast.success(t('worktrees.toast.created', { name: res.value.name }));
    void tabs.open(res.value.path);
  }
</script>

<DialogShell testid="worktree-add-dialog" title={t('worktrees.add.title')} width={520} onclose={() => close()} onsubmit={() => void submit()}>
  <div class="field" role="radiogroup" aria-label={t('worktrees.add.mode')}>
    <label class="radio">
      <input type="radio" name="wt-mode" value="new" data-testid="worktree-add-mode-new" bind:group={mode} disabled={busy} />
      {t('worktrees.add.mode.new')}
    </label>
    <label class="radio">
      <input type="radio" name="wt-mode" value="existing" data-testid="worktree-add-mode-existing" bind:group={mode} disabled={busy || free.length === 0} />
      {t('worktrees.add.mode.existing')}
    </label>
  </div>

  {#if mode === 'existing'}
    <div class="field">
      <label for="wt-existing">{t('worktrees.add.branch')}</label>
      <select id="wt-existing" class="select" data-testid="worktree-add-branch-select" data-autofocus disabled={busy} bind:value={existing} onchange={() => (error = null)}>
        {#each free as b (b)}<option value={b}>{b}</option>{/each}
      </select>
      {#if free.length === 0}<span class="muted">{t('worktrees.add.noFreeBranch')}</span>{/if}
      {#if error?.field === 'branch'}<span class="field-error" role="alert" data-testid="worktree-add-error">{error.message}</span>{/if}
    </div>
  {:else}
    <div class="field">
      <label for={ids.name}>{t('worktrees.add.name')}</label>
      <input
        id={ids.name}
        class="input"
        data-testid="worktree-add-name-input"
        data-autofocus
        autocomplete="off"
        spellcheck="false"
        disabled={busy}
        aria-invalid={nameError ? 'true' : undefined}
        value={name}
        oninput={onName}
      />
      {#if nameError}<span class="field-error" role="alert" data-testid="worktree-add-error">{nameError}</span>{/if}
    </div>
    <div class="field">
      <label for="wt-start">{t('worktrees.add.startPoint')}</label>
      <select id="wt-start" class="select" data-testid="worktree-add-start-select" disabled={busy} bind:value={startPoint}>
        {#each startChoices as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
      </select>
    </div>
  {/if}

  <div class="field">
    <label for={ids.path}>{t('worktrees.add.path')}</label>
    <div class="row">
      <input
        id={ids.path}
        class="input"
        data-testid="worktree-add-path-input"
        autocomplete="off"
        spellcheck="false"
        disabled={busy}
        aria-invalid={error?.field === 'path' ? 'true' : undefined}
        bind:value={path}
        oninput={() => {
          pathAuto = false;
          if (error?.field === 'path') error = null;
        }}
      />
      <button type="button" class="btn" data-testid="worktree-add-browse-btn" disabled={busy} onclick={() => void browse()}>{t('worktrees.add.browse')}</button>
    </div>
    {#if error?.field === 'path'}
      <span class="field-error" role="alert" data-testid="worktree-add-path-error">{error.message}</span>
    {:else}
      <span class="muted hint">{t('worktrees.add.pathHint')}</span>
    {/if}
  </div>

  {#snippet footer()}
    <button type="button" class="btn" data-testid="worktree-add-cancel-btn" onclick={() => close()}>{t('worktrees.add.cancel')}</button>
    <button type="button" class="btn btn-primary" data-testid="worktree-add-submit-btn" disabled={!canSubmit} onclick={() => void submit()}>{t('worktrees.add.submit')}</button>
  {/snippet}
</DialogShell>

<style>
  .row {
    display: flex;
    gap: 6px;
  }
  .radio {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .hint {
    font-size: 12px;
  }
</style>
