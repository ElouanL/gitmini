// Degraded watcher mode of the worktree (limit inotify, ) : `StatusSnapshot.watcherDegraded`.
// `layout-hint-banner[data-hint=watcher-degraded]` is displayed as long as the mode is active.
// `status_get` is restarted when the window regains focus, then every 5 seconds while it keeps the focus.
// The backend emits a `repo:changed` all kinds when the mode switches; the front has to follow the last snapshot.
import { uiFor } from './ui.svelte';
import { activeSession, scopedStore, type Session } from './session.svelte';

const DEGRADED_POLL_MS = 5000;

/** An interval that can be started and stopped at will; starting twice leaves the running one alone. */
function createPoller(tick: () => void, ms: number) {
  let timer: ReturnType<typeof setInterval> | null = null;
  return {
    start(): void {
      timer ??= setInterval(tick, ms);
    },
    stop(): void {
      if (timer) clearInterval(timer);
      timer = null;
    },
  };
}

function createWatcher(owner: Session) {
  const ui = uiFor(owner);
  let refresh: (() => void) | null = null;
  let degraded = false;
  let listening = false;
  const poller = createPoller(() => refresh?.(), DEGRADED_POLL_MS);

  function hasFocus(): boolean {
    return typeof document === 'undefined' || (document.hasFocus() && owner === activeSession.current);
  }

  function startTimer(): void {
    if (refresh && hasFocus()) poller.start();
  }

  function onFocus(): void {
    if (!degraded || owner !== activeSession.current) return;
    refresh?.(); // Back to focus: immediate editing
    startTimer();
  }

  function listen(): void {
    if (listening || typeof window === 'undefined') return;
    listening = true;
    window.addEventListener('focus', onFocus);
    window.addEventListener('blur', poller.stop);
  }

  function unlisten(): void {
    if (!listening || typeof window === 'undefined') return;
    listening = false;
    window.removeEventListener('focus', onFocus);
    window.removeEventListener('blur', poller.stop);
  }

  /** Called to each new `StatusSnapshot` with its `watcherDegraded`; `refreshStatus` restarts `status_get`. */
  function sync(flag: boolean, refreshStatus: () => void): void {
    refresh = refreshStatus;
    degraded = flag;
    if (flag) {
      ui.showHint('watcher-degraded');
      listen();
      startTimer();
    } else {
      ui.hideHint('watcher-degraded');
      poller.stop();
      unlisten();
    }
  }

  /** Closing of the repository: no more survey. */
  function stop(): void {
    degraded = false;
    poller.stop();
    unlisten();
    ui.hideHint('watcher-degraded');
  }

  return { sync, stop, reset: stop };
}
const binding = scopedStore('watcher', createWatcher);
export function syncWatcherDegraded(flag: boolean, refresh: () => void, owner: Session = activeSession.current): void {
  binding.for(owner).sync(flag, refresh);
}
export function stopWatcherDegraded(owner: Session = activeSession.current): void {
  binding.for(owner).stop();
}
