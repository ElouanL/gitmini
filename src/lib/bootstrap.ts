// Starting (03 "Detailed Behaviour" §1), in order: `app_info` (absence / too old: blocking screen, adjustments update
// after paint in production), then `settings_get` and `repo_recent_list`, then theme and layout applied before the
// first display, then the `gitmini:app-ready` mark, then the explicit repository to open or, failing that, the most
// recently opened one.
import { commands } from './ipc/commands';
import { normalizeTabs, type Settings } from './ipc/settings-types';
import { startEvents } from './ipc/events';
import { setTransport } from './ipc/transport';
import { installErrorRouting } from './errors/handle';
import { perfMarkAfterPaint, startPerfIfRequested } from './perf';
import { t } from '../i18n/index';
import { app } from './stores/app.svelte';
import { autoFetch } from './stores/auto-fetch';
import { updates } from './updates/global.svelte';
import { updaterAvailable } from './ipc/updater';
import { toast } from './stores/toast.svelte';
import { repo } from './stores/repo.svelte';
import { wireEvents } from './stores/wiring';
import { reportError } from './errors/report';
import type { AppError, AppInfo } from './ipc/types';

/** Transport dummy `?mock=1`: development only (excludes production build by `import.meta.env.DEV`). */
async function maybeInstallMock(): Promise<void> {
  if (import.meta.env.DEV && typeof location !== 'undefined' && new URLSearchParams(location.search).has('mock')) {
    const { createMockTransport } = await import('./mock/transport');
    setTransport(createMockTransport());
  }
}

/** `app_info`, or `null` after recording why the backend did not answer (blocking boot-error screen). */
async function loadAppInfo(): Promise<AppInfo | null> {
  try {
    return await commands.appInfo();
  } catch (e) {
    app.bootError = e as AppError;
    reportError(e, { command: 'app_info', quiet: true });
    return null;
  }
}

/** The building e2e is installed before listening to events: no event is lost. */
async function installE2eSupport(): Promise<void> {
  document.documentElement.dataset.e2e = ''; // animations disabled (GITMINI_TEST_MODE, )
  // Embedded font (deterministic renderings): only if the build contains it. `VITE_GITMINI_E2E` is replaced with the
  // compilation: in the production build the branch disappears, and with it the chunk and the font files.
  if (import.meta.env.DEV || import.meta.env.VITE_GITMINI_E2E === '1') {
    const font = await import('../styles/e2e-font');
    await font.e2eFontReady();
  }
  const { installBridge } = await import('./test-bridge');
  installBridge();
}

/** Git is missing or too old: the `welcome-git-error` blocking screen is what gets painted, and nothing else starts. */
async function startWithGitError(info: AppInfo): Promise<void> {
  app.ready = true;
  await perfMarkAfterPaint('gitmini:app-ready', { screen: 'git-error' });
  // Read the opt-out preference after paint even when Git is unavailable.
  if (!updaterAvailable(info.e2e)) return;
  try {
    app.load(await commands.settingsGet());
    updates.start();
  } catch (e) { reportError(e, { command: 'settings_get', quiet: true }); }
}

/**
 * The settings and the recent repositories, read together. A failed settings read is reported and gives empty settings.
 */
async function loadSettingsAndRecents(): Promise<{ settings: Settings; settingsLoaded: boolean }> {
  let settingsLoaded = true;
  const [settings] = await Promise.all([commands.settingsGet().catch((e): Settings => {
    settingsLoaded = false;
    reportError(e, { command: 'settings_get' });
    return {};
  }), repo.refreshRecents()]);
  return { settings, settingsLoaded };
}

/**
 * An explicit `gitmini <path>` always takes priority. Otherwise the first recent entry is
 * the most recently opened repository (the backend persists it in that order).
 */
async function openStartupRepos(settings: Settings, initialPath: string | null): Promise<void> {
  const saved = normalizeTabs('workspace.tabs' in settings ? settings['workspace.tabs'] : null);
  if (saved !== null) {
    await repo.restore(saved, initialPath);
    return;
  }
  const startupPath = initialPath ?? repo.recents[0]?.path;
  if (startupPath) await repo.open(startupPath);
}

export async function bootstrap(): Promise<void> {
  updates.stop();
  autoFetch.stop();
  installErrorRouting();
  wireEvents();
  app.bootError = null;
  await maybeInstallMock();

  const info = await loadAppInfo();
  if (!info) return;
  app.info = info;

  if (info.e2e) await installE2eSupport();
  startPerfIfRequested();

  if (info.gitError) {
    await startWithGitError(info);
    return;
  }

  await startEvents();
  const { settings, settingsLoaded } = await loadSettingsAndRecents();
  app.load(settings);
  app.ready = true;
  // Corrupt settings.json: renamed .bak, default values (03 "Other situations").
  if (info.settingsRecovered) toast.info(t('toast.settingsRecovered'));
  // `gitmini:app-ready` at the first real paint (double rAF), before opening the repository: B1 measures what the user
  // sees.
  await perfMarkAfterPaint('gitmini:app-ready');
  if (settingsLoaded) {
    updates.start();
    autoFetch.start();
  }
  await openStartupRepos(settings, info.initialPath);
}
