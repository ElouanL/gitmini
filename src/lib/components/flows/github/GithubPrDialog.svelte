<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { refs, session, openDialog } = captureStores();
  // `github-pr-dialog` (10 §GitHub): opened by the `create-pr` entry of the branch menu and by `github.createPr`, for a branch that is
  // published. On open: `github_pr_defaults` fills the title and description from the tip commit and the base from the repository's default
  // branch; a branch that already has an open pull request only offers to open it. On submit: `github_create_pr`, then a toast with a button
  // to open the pull request. Logged out: log in here, or fall back on the "compare" page of GitHub in the browser.
  import { onMount } from 'svelte';
  import type { DialogProps } from '$lib/dialogs/registry';
  import { commands, type GithubPrDefaults } from '$lib/ipc/commands';
  import { github } from '$lib/stores/github.svelte';
  import { toast } from '$lib/stores/toast.svelte';
  import { reportError } from '$lib/errors/report';
  import { t, tp } from '$i18n/index';
  import DialogShell from '$lib/components/dialogs-base/DialogShell.svelte';
  import { openUrl, titleProblem } from './pr';

  interface Props extends DialogProps<boolean> {
    branch: string;
  }

  let { branch, close }: Props = $props();

  let defaults = $state.raw<GithubPrDefaults | null>(null);
  let loading = $state(false);
  let loadError = $state<string | null>(null);
  let title = $state('');
  let body = $state('');
  let base = $state('');
  let draft = $state(false);
  let busy = $state(false);
  let error = $state<{ field: 'title' | 'base' | 'form'; message: string } | null>(null);

  const unpushed = $derived(refs.snapshot?.local.find((b) => b.name === branch)?.upstream?.ahead ?? 0);
  const baseChoices = $derived([...new Set((refs.snapshot?.remote ?? []).map((b) => b.name))].sort());
  const existing = $derived(defaults?.existing ?? null);

  /** An expired or revoked token: the backend dropped it, the dialog goes back to its logged-out state. */
  const lostLogin = (e: { code: string; details?: Record<string, unknown> | null }): boolean => {
    if (e.code !== 'AUTH_REQUIRED' || e.details?.github !== true) return false;
    github.setLoggedOut();
    return true;
  };

  async function load(): Promise<void> {
    const repoId = session.repoId;
    if (repoId === null) return;
    loading = true;
    loadError = null;
    try {
      const d = await commands.githubPrDefaults({ repoId, branch });
      defaults = d;
      title = d.title;
      body = d.body;
      base = d.base;
    } catch (e) {
      reportError(e, {
        command: 'github_pr_defaults',
        onError: (err) => {
          if (lostLogin(err)) return true;
          loadError = err.message;
          return true;
        },
      });
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void github.ensureLoaded().then(() => (github.loggedIn ? load() : undefined));
  });

  async function login(): Promise<void> {
    await openDialog('github-login-dialog');
    if (github.loggedIn) await load();
  }

  async function browser(): Promise<void> {
    close();
    await (await import('../remotes/remote-ops')).openPullRequest(branch, session);
  }

  async function submit(): Promise<void> {
    if (busy || !github.loggedIn || !defaults || existing) return;
    const repoId = session.repoId;
    if (repoId === null) return;
    const problem = titleProblem(title);
    if (problem) {
      error = { field: 'title', message: t(`github.pr.error.title.${problem}`) };
      return;
    }
    const baseName = base.trim();
    if (baseName === '') {
      error = { field: 'base', message: t('github.pr.error.base.empty') };
      return;
    }
    busy = true;
    error = null;
    try {
      const pr = await commands.githubCreatePr({ repoId, branch, base: baseName, title: title.trim(), body: body.trim() || null, draft });
      close(true);
      toast.success(t('github.pr.toast.created', { number: pr.number }), {
        timeoutMs: 10_000,
        actions: [{ testid: 'toast-open-pr-btn', label: t('github.pr.toast.open'), run: () => openUrl(pr.url) }],
      });
    } catch (e) {
      reportError(e, {
        command: 'github_create_pr',
        onError: (err) => {
          if (lostLogin(err)) return true;
          if (err.code === 'ALREADY_EXISTS' && err.details?.what === 'github-pr') {
            // Someone opened it in the meantime: show it instead of the form.
            void load();
            return true;
          }
          const field = err.details?.field;
          if (err.code === 'INVALID_ARGUMENT' && (field === 'title' || field === 'base')) {
            error = { field, message: err.message };
            return true;
          }
          if ((err.code === 'INVALID_ARGUMENT' && field === 'branch') || (err.code === 'NOT_FOUND' && err.details?.what === 'remote-branch')) {
            error = { field: 'form', message: err.message };
            return true;
          }
          return false;
        },
      });
    } finally {
      busy = false;
    }
  }
</script>

<DialogShell testid="github-pr-dialog" title={t('github.pr.title')} width={540} onclose={() => close()} onsubmit={() => void submit()}>
  {#if github.status === null}
    <p class="muted">{t('github.menu.loading')}</p>
  {:else if !github.loggedIn}
    <p class="muted" data-testid="github-pr-logged-out">{t('github.pr.loggedOut')}</p>
  {:else if loadError !== null}
    <p class="field-error" role="alert" data-testid="github-pr-load-error">{loadError}</p>
  {:else if loading || defaults === null}
    <p class="muted" data-testid="github-pr-loading">{t('github.pr.loading')}</p>
  {:else if existing}
    <p data-testid="github-pr-existing">{t('github.pr.existing', { branch, number: existing.number })}</p>
  {:else}
    <p class="muted summary" data-testid="github-pr-summary">{t('github.pr.summary', { branch, repo: defaults.slug })}</p>
    <div class="field">
      <label for="github-pr-title">{t('github.pr.titleField')}</label>
      <input
        id="github-pr-title"
        class="input"
        type="text"
        autocomplete="off"
        spellcheck="true"
        data-testid="github-pr-title-input"
        data-autofocus
        disabled={busy}
        aria-invalid={error?.field === 'title' ? 'true' : undefined}
        bind:value={title}
        oninput={() => {
          if (error?.field === 'title') error = null;
        }}
      />
      {#if error?.field === 'title'}<span class="field-error" data-testid="github-pr-error" role="alert">{error.message}</span>{/if}
    </div>
    <div class="field">
      <label for="github-pr-body">{t('github.pr.body')}</label>
      <textarea id="github-pr-body" class="textarea" rows="6" data-testid="github-pr-body-input" disabled={busy} bind:value={body}></textarea>
    </div>
    <div class="field">
      <label for="github-pr-base">{t('github.pr.base')}</label>
      <input
        id="github-pr-base"
        class="input"
        type="text"
        list="github-pr-base-list"
        autocomplete="off"
        spellcheck="false"
        data-testid="github-pr-base-input"
        disabled={busy}
        aria-invalid={error?.field === 'base' ? 'true' : undefined}
        bind:value={base}
        oninput={() => {
          if (error?.field === 'base') error = null;
        }}
      />
      <datalist id="github-pr-base-list">
        {#each baseChoices as name (name)}<option value={name}></option>{/each}
      </datalist>
      {#if error?.field === 'base'}<span class="field-error" data-testid="github-pr-error" role="alert">{error.message}</span>{/if}
    </div>
    <label class="checkbox">
      <input type="checkbox" data-testid="github-pr-draft-checkbox" disabled={busy} bind:checked={draft} />
      <span>{t('github.pr.draft')}</span>
    </label>
    {#if unpushed > 0}
      <p class="muted hint" data-testid="github-pr-unpushed">{tp('github.pr.hint.unpushed', unpushed, { branch })}</p>
    {/if}
    {#if error?.field === 'form'}<p class="field-error" data-testid="github-pr-error" role="alert">{error.message}</p>{/if}
  {/if}

  {#snippet footer()}
    <button type="button" class="btn" data-testid="github-pr-cancel-btn" disabled={busy} onclick={() => close()}>{t('github.pr.cancel')}</button>
    {#if github.status !== null && !github.loggedIn}
      <button type="button" class="btn" data-testid="github-pr-browser-btn" onclick={() => void browser()}>{t('github.pr.browser')}</button>
      <button type="button" class="btn btn-primary" data-testid="github-pr-login-btn" onclick={() => void login()}>{t('github.menu.login')}</button>
    {:else if loadError !== null}
      <button type="button" class="btn btn-primary" data-testid="github-pr-retry-btn" onclick={() => void load()}>{t('github.pr.retry')}</button>
    {:else if existing}
      <button type="button" class="btn btn-primary" data-testid="github-pr-existing-open-btn" data-autofocus onclick={() => { openUrl(existing.url); close(); }}>
        {t('github.pr.existing.open', { number: existing.number })}
      </button>
    {:else}
      <button type="button" class="btn btn-primary" data-testid="github-pr-submit-btn" disabled={busy || !github.loggedIn || defaults === null} onclick={() => void submit()}>
        {t('github.pr.submit')}
      </button>
    {/if}
  {/snippet}
</DialogShell>

<style>
  .summary {
    margin: 0 0 12px;
  }
  .hint {
    margin: 8px 0 0;
    font-size: 12px;
  }
</style>
