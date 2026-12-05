<script lang="ts">
  // Settings (03): `settings-dialog`, `settings-theme-select`, `settings-pull-mode-select`, `settings-editor-command-input`,
  // `settings-fetch-auto-select`, `settings-diff-context-select`, `settings-graph-dim-unreachable-checkbox`, `settings-proxy-mode-select`, `settings-proxy-url-input`, `settings-close-btn`. Each change calls `settings_set` (debum 300 ms).
  import type { DialogProps } from '$lib/dialogs/registry';
  import { onMount } from 'svelte';
  import { updates } from '$lib/updates/global.svelte';
  import { DIFF_CONTEXT_CHOICES, FETCH_AUTO_CHOICES, normalizeDiffContext, type DiffContextSetting, type FetchAutoSetting, type ProxyModeSetting, type PullModeSetting, type ThemeSetting } from '$lib/ipc/settings-types';
  import { app } from '$lib/stores/app.svelte';
  import { t, tp } from '$i18n/index';
  import DialogShell from '../dialogs-base/DialogShell.svelte';

  let { close }: DialogProps<void> = $props();

  let editorDraft = $state(app.get('editor.command') ?? '');
  let editorError = $state<string | null>(null);
  let editorToken = 0;

  let proxyDraft = $state(app.get('network.proxy.url') ?? '');
  let proxyError = $state<string | null>(null);
  let proxyToken = 0;
  const PROXY_URL = /^(https?|socks5h?):\/\/[^\s/?#]+\/?$/i;

  const theme = $derived(app.get('theme'));
  const proxyMode = $derived(app.get('network.proxy.mode'));
  const pullMode = $derived(app.get('pull.mode'));
  const fetchAuto = $derived(app.get('fetch.auto'));
  const diffContext = $derived(normalizeDiffContext(app.get('diff.contextLines')));
  const dim = $derived(app.get('graph.dimUnreachable'));
  onMount(() => { void updates.refresh(); });

  function closeDialog(): void {
    void app.flush();
    close();
  }

  function onEditorInput(): void {
    const value = editorDraft.trim();
    const token = ++editorToken;
    if (value !== '' && !value.includes('{path}')) {
      // Local validation: an order without {path} is never sent.
      editorError = t('settings.editorCommand.missingPath');
      return;
    }
    editorError = null;
    void app.set('editor.command', value === '' ? null : value, { optimistic: false }).then((err) => {
      if (token === editorToken) editorError = err ? err.message : null;
    });
  }

  function onProxyInput(): void {
    const value = proxyDraft.trim();
    const token = ++proxyToken;
    if (value !== '' && !PROXY_URL.test(value)) {
      // Local validation: an obviously invalid URL is never sent (the backend checks it again).
      proxyError = t('settings.proxy.invalid');
      return;
    }
    proxyError = null;
    void app.set('network.proxy.url', value === '' ? null : value, { optimistic: false }).then((err) => {
      if (token === proxyToken) proxyError = err ? err.message : null;
    });
  }
</script>

<DialogShell testid="settings-dialog" title={t('settings.title')} width={480} onclose={closeDialog}>
  <div class="field">
    <label for="settings-theme">{t('settings.theme')}</label>
    <select
      id="settings-theme"
      class="select"
      data-testid="settings-theme-select"
      value={theme}
      onchange={(e) => void app.set('theme', e.currentTarget.value as ThemeSetting)}
    >
      <option value="system">{t('settings.theme.system')}</option>
      <option value="light">{t('settings.theme.light')}</option>
      <option value="dark">{t('settings.theme.dark')}</option>
      <option value="octobre-rose">{t('settings.theme.octobre-rose')}</option>
      <option value="retro">{t('settings.theme.retro')}</option>
      <option value="ocean">{t('settings.theme.ocean')}</option>
      <option value="foret">{t('settings.theme.foret')}</option>
    </select>
  </div>

  <div class="field">
    <label for="settings-pull-mode">{t('settings.pullMode')}</label>
    <select
      id="settings-pull-mode"
      class="select"
      data-testid="settings-pull-mode-select"
      value={pullMode}
      onchange={(e) => void app.set('pull.mode', e.currentTarget.value as PullModeSetting)}
    >
      <option value="ff-only">{t('settings.pullMode.ff-only')}</option>
      <option value="rebase">{t('settings.pullMode.rebase')}</option>
    </select>
  </div>

  <div class="field">
    <label for="settings-fetch-auto">{t('settings.fetchAuto')}</label>
    <select
      id="settings-fetch-auto"
      class="select"
      data-testid="settings-fetch-auto-select"
      value={String(fetchAuto)}
      aria-describedby="settings-fetch-auto-hint"
      onchange={(e) => void app.set('fetch.auto', Number(e.currentTarget.value) as FetchAutoSetting)}
    >
      {#each FETCH_AUTO_CHOICES as minutes (minutes)}
        <option value={String(minutes)}>{t(minutes === 0 ? 'settings.fetchAuto.off' : `settings.fetchAuto.${minutes}`)}</option>
      {/each}
    </select>
    <div class="muted hint" id="settings-fetch-auto-hint">{t('settings.fetchAuto.hint')}</div>
  </div>

  <div class="field">
    <label for="settings-diff-context">{t('settings.diffContext')}</label>
    <select
      id="settings-diff-context"
      class="select"
      data-testid="settings-diff-context-select"
      value={String(diffContext)}
      aria-describedby="settings-diff-context-hint"
      onchange={(e) => void app.set('diff.contextLines', Number(e.currentTarget.value) as DiffContextSetting)}
    >
      {#each DIFF_CONTEXT_CHOICES as n (n)}
        <option value={String(n)}>{tp('diff.context.option', n)}</option>
      {/each}
    </select>
    <div class="muted hint" id="settings-diff-context-hint">{t('settings.diffContext.hint')}</div>
  </div>

  <div class="field">
    <label for="settings-editor">{t('settings.editorCommand')}</label>
    <input
      id="settings-editor"
      class="input mono"
      data-testid="settings-editor-command-input"
      type="text"
      spellcheck="false"
      autocomplete="off"
      placeholder={t('settings.editorCommand.placeholder')}
      aria-invalid={editorError ? 'true' : 'false'}
      aria-describedby="settings-editor-hint"
      bind:value={editorDraft}
      oninput={onEditorInput}
    />
    {#if editorError}
      <div class="field-error" data-testid="settings-editor-command-error" role="alert">{editorError}</div>
    {/if}
    <div class="muted hint" id="settings-editor-hint">{t('settings.editorCommand.hint')}</div>
  </div>

  <div class="field">
    <label class="checkbox">
      <input
        type="checkbox"
        data-testid="settings-graph-dim-unreachable-checkbox"
        checked={dim}
        onchange={(e) => void app.set('graph.dimUnreachable', e.currentTarget.checked)}
      />
      <span>{t('settings.dimUnreachable')}</span>
    </label>
  </div>

  <div class="field">
    <label for="settings-proxy-mode">{t('settings.proxy')}</label>
    <select
      id="settings-proxy-mode"
      class="select"
      data-testid="settings-proxy-mode-select"
      value={proxyMode}
      aria-describedby="settings-proxy-hint"
      onchange={(e) => void app.set('network.proxy.mode', e.currentTarget.value as ProxyModeSetting)}
    >
      <option value="system">{t('settings.proxy.system')}</option>
      <option value="none">{t('settings.proxy.none')}</option>
      <option value="manual">{t('settings.proxy.manual')}</option>
    </select>
    {#if proxyMode === 'manual'}
      <input
        id="settings-proxy-url"
        class="input mono"
        data-testid="settings-proxy-url-input"
        type="text"
        spellcheck="false"
        autocomplete="off"
        aria-label={t('settings.proxy.url')}
        placeholder={t('settings.proxy.url.placeholder')}
        aria-invalid={proxyError ? 'true' : 'false'}
        bind:value={proxyDraft}
        oninput={onProxyInput}
      />
      {#if proxyError}
        <div class="field-error" data-testid="settings-proxy-url-error" role="alert">{proxyError}</div>
      {/if}
    {/if}
    <div class="muted hint" id="settings-proxy-hint">{t('settings.proxy.hint')}</div>
  </div>

  {#snippet footer()}
    <button type="button" class="btn btn-primary" data-testid="settings-close-btn" onclick={closeDialog}>{t('settings.close')}</button>
  {/snippet}

  <section class="updates" aria-label={t('updates.title')}>
    <strong>{t('updates.title')}</strong>
    <p data-testid="settings-app-version">{t('updates.currentVersion', { version: app.info?.version ?? '—' })}</p>
    <label class="checkbox">
      <input type="checkbox" data-testid="settings-updates-auto-checkbox" checked={app.get('updates.auto')}
        disabled={!updates.view.status.enabled}
        onchange={(e) => void app.set('updates.auto', e.currentTarget.checked)} />
      <span>{t('updates.automatic')}</span>
    </label>
    {#if updates.view.status.enabled}
      <div class="field">
        <label for="settings-updates-channel">{t('updates.channel')}</label>
        <select
          id="settings-updates-channel"
          class="select"
          data-testid="settings-updates-channel-select"
          value={app.get('updates.channel')}
          aria-describedby="settings-updates-channel-hint"
          onchange={(e) => void app.set('updates.channel', e.currentTarget.value as 'stable' | 'beta')}
        >
          <option value="stable">{t('updates.channel.stable')}</option>
          <option value="beta">{t('updates.channel.beta')}</option>
        </select>
        <div class="muted hint" id="settings-updates-channel-hint">{t('updates.channel.hint')}</div>
      </div>
    {/if}
    <p class="muted" data-testid="settings-update-status" role="status">{updates.message}</p>
    {#if updates.view.status.notes}<p class="notes" data-testid="settings-update-notes">{updates.view.status.notes}</p>{/if}
    <div class="update-actions">
      {#if updates.canUpdate}
        <button type="button" class="btn btn-primary" data-testid="settings-update-install-btn"
          onclick={() => void updates.update()}>{updates.view.status.phase === 'error' ? t('updates.retry') : t('updates.update')}</button>
      {/if}
      <button type="button" class="btn" data-testid="settings-update-check-btn"
        disabled={!updates.view.status.enabled || ['checking', 'downloading', 'installing'].includes(updates.view.status.phase)}
        onclick={() => void updates.check()}>{t('updates.check')}</button>
    </div>
  </section>
</DialogShell>

<style>
  .update-actions {
    display: flex;
    gap: 8px;
  }
  .hint {
    font-size: 12px;
  }
  .checkbox {
    font-weight: 400;
    color: var(--fg);
    font-size: 13px;
  }
  .updates { border-top: 1px solid var(--border); padding-top: 16px; font-size: 13px; }
  .updates p { margin: 8px 0; }
  .notes { white-space: pre-wrap; max-height: 120px; overflow: auto; }
</style>
