// Repository workspace: ordered tabs, active repository and persisted startup session.
import { commands } from '../ipc/commands';
import type { AppError, ErrorCode, HeadInfo, RecentRepo, RepoInfo } from '../ipc/types';
import type { TabsSetting } from '../ipc/settings-types';
import { confirmAction } from '../dialogs/confirm';
import { closeAllDialogs, setTabActivator } from '../dialogs/registry';
import { dialogStack } from '../dialogs/stack.svelte';
import { reportError } from '../errors/report';
import { perfMark } from '../perf';
import { t } from '../../i18n/index';
import { app } from './app.svelte';
import { graphFor } from './graph.svelte';
import { opFor } from './op.svelte';
import { refsFor } from './refs.svelte';
import { activeSession, Session } from './session.svelte';
import { statusFor } from './status.svelte';
import { uiFor } from './ui.svelte';
import { undoFor } from './undo.svelte';
import { toast } from './toast.svelte';
import { insertionIndex } from './worktree-tabs';

export interface OpenError {
  code: ErrorCode;
  reason: string | null;
  message: string;
  path: string;
  details: Record<string, unknown>;
}
const OPEN_ERROR_CODES: ReadonlySet<ErrorCode> = new Set(['NOT_A_REPO', 'NOT_FOUND', 'UNSUPPORTED_REPO_FORMAT']);

/** Opening errors that get a screen of their own; `NOT_FOUND` only when it is the path that is missing. */
function hasOwnScreen(er: AppError): boolean {
  if (!OPEN_ERROR_CODES.has(er.code)) return false;
  return er.code !== 'NOT_FOUND' || er.details?.what === 'path';
}

interface OpenOptions {
  /** Bring the tab forward (default: yes). */
  activate?: boolean;
  /** Startup restore: failures stay quiet. */
  restoring?: boolean;
  /** A folder that is not a repository is offered `git init` instead of an error. */
  offerInit?: boolean;
}

/** A saved path to open, with its place in the saved tab strip (-1: it was not saved there). */
interface SavedPath {
  path: string;
  rank: number;
}

/** The saved paths in the order they are opened: the preferred one first, each keeping its rank in the saved strip. */
function openingOrder(paths: readonly string[], preferred: string | null): SavedPath[] {
  const order = paths.map((path, rank) => ({ path, rank }));
  if (preferred === null) return order;
  const at = order.findIndex((entry) => entry.path === preferred);
  const first = at < 0 ? { path: preferred, rank: -1 } : order.splice(at, 1)[0]!;
  return [first, ...order];
}

/** Stable view captured by an action: reading it after await still refers to its original tab. */
export class RepoView {
  constructor(private readonly captured?: Session) {}
  get owner(): Session { return this.captured ?? activeSession.current; }
  get info(): RepoInfo | null { return this.owner.info; }
  set info(value: RepoInfo | null) { this.owner.info = value; }
  get missing(): boolean { return this.owner.missing; }
  set missing(value: boolean) { this.owner.missing = value; }
  get isOpen(): boolean { return this.info !== null; }
  get id(): number | null { return this.info?.id ?? this.owner.repoId; }
  get name(): string { return this.info?.name ?? ''; }
  get head(): HeadInfo | null {
    return refsFor(this.owner).head ?? statusFor(this.owner).snapshot?.head ?? this.info?.head ?? null;
  }

  markMissing(): void {
    if (!this.info || this.missing) return;
    this.missing = true;
    this.owner.attention = true;
    statusFor(this.owner).deactivate();
    if (this.owner === activeSession.current) closeAllDialogs();
  }
  closeMissing(): Promise<void> { return repo.close(this.owner); }
}

class RepoStore extends RepoView {
  tabs = $state.raw<Session[]>([]);
  recents = $state.raw<RecentRepo[]>([]);
  openError = $state.raw<OpenError | null>(null);
  opening = $state(false);
  attempted = $state(false);
  restoring = $state(false);
  #title = Promise.resolve();
  #lastOpenedPath: string | null = null;
  /** Set by `open(..., { offerInit })` when the folder exists but is not a repository. */
  #plainFolder: string | null = null;

  async refreshRecents(): Promise<void> {
    try { this.recents = await commands.repoRecentList(); }
    catch (e) { reportError(e, { command: 'repo_recent_list', quiet: true }); }
  }

  async open(path: string, opts: OpenOptions = {}): Promise<boolean> {
    if (this.opening) return false;
    this.#lastOpenedPath = null;
    const activate = opts.activate ?? true;
    const existing = this.tabs.find((tab) => tab.info?.workdir === path);
    if (existing) {
      this.#lastOpenedPath = existing.info!.workdir;
      if (activate) this.activate(existing);
      return true;
    }
    const previous = activeSession.current;
    this.opening = true;
    this.attempted = true;
    this.openError = null;
    try {
      perfMark('gitmini:repo-open-start');
      const info = await commands.repoOpen({ path });
      this.#lastOpenedPath = info.workdir;
      this.adopt(info, activate && activeSession.current === previous);
      return true;
    } catch (e) {
      reportError(e, {
        command: 'repo_open', quiet: opts.restoring, onError: (er) => this.#onOpenError(er, path, opts),
      });
      await this.refreshRecents();
      return false;
    } finally { this.opening = false; }
  }

  /** The opening errors that get a screen of their own (`openError`, or the offer to `git init`). `true` = handled. */
  #onOpenError(er: AppError, path: string, opts: OpenOptions): boolean {
    if (opts.offerInit && er.code === 'NOT_A_REPO' && !er.details?.reason) {
      this.#plainFolder = path;
      return true;
    }
    if (!hasOwnScreen(er)) return false;
    this.openError = {
      code: er.code, reason: typeof er.details?.reason === 'string' ? er.details.reason : null,
      message: er.message, path, details: er.details ?? {},
    };
    if (this.tabs.length && !opts.restoring) toast.error(er.message, { title: path });
    return true;
  }

  /** `git init` in a plain folder, then adopts it as a new tab. */
  /**
   * Opens a folder in the place of the tab on screen: the new tab takes that tab's spot in the strip and the old one
   * closes, as its cross would (what is on disk stays, the screen state goes). Nothing is replaced when the folder
   * already has a tab (it is brought forward), when the tab on screen is busy, or when the user went elsewhere while it
   * opened: it then opens like `open` does, next to the others.
   */
  async openHere(path: string): Promise<boolean> {
    const previous = activeSession.current;
    if (this.tabs.some((tab) => tab.info?.workdir === path) || !this.tabs.includes(previous) || opFor(previous).busy) {
      return this.open(path);
    }
    if (!(await this.open(path))) return false;
    const added = this.tabs.find((tab) => tab.info?.workdir === path);
    if (!added || added === previous || activeSession.current !== added || !this.tabs.includes(previous)) return true;
    const others = this.tabs.filter((tab) => tab !== added);
    const at = others.indexOf(previous);
    this.tabs = [...others.slice(0, at), added, ...others.slice(at)];
    await this.close(previous);
    return true;
  }

  async init(path: string): Promise<boolean> {
    if (this.opening) return false;
    this.opening = true;
    this.attempted = true;
    this.openError = null;
    try {
      const info = await commands.repoInit({ path });
      this.#lastOpenedPath = info.workdir;
      this.adopt(info);
      return true;
    } catch (e) {
      reportError(e, { command: 'repo_init' });
      return false;
    } finally { this.opening = false; }
  }

  /** Folder picker flow: a folder that is not a repository is offered `git init` instead of an error. */
  async openOrInit(path: string): Promise<boolean> {
    this.#plainFolder = null;
    if (await this.open(path, { offerInit: true })) return true;
    if (this.#plainFolder !== path) return false;
    const confirmed = await confirmAction({
      action: 'repo-init',
      title: t('repo.init.title'),
      message: t('repo.init.message', { path }),
      confirmLabel: t('repo.init.confirm'),
    });
    return confirmed && this.init(path);
  }

  /** Clone returns an already-open handle; adding it must not close any other tab. */
  adopt(info: RepoInfo, activate = true): void {
    const existing = this.tabs.find((tab) => tab.info?.workdir === info.workdir);
    if (existing) {
      if (activate) this.activate(existing);
      return;
    }
    const owner = new Session();
    const gen = owner.begin(info.id);
    owner.info = info;
    void this.loadIcon(owner, gen, info.id);
    // Next to the other worktrees of the same repository, when there are any.
    const at = insertionIndex(this.tabs.map((tab) => tab.info), info);
    this.tabs = [...this.tabs.slice(0, at), owner, ...this.tabs.slice(at)];
    opFor(owner).setState(info.opState);
    graphFor(owner).onIndexComplete(() => {
      if (!owner.isCurrent(gen)) return;
      void refsFor(owner).reloadRefs();
      void statusFor(owner).refresh();
    });
    if (activate) this.activate(owner);
    const graph = graphFor(owner);
    void graph.loadFirstPage();
    void refsFor(owner).reloadRefs();
    void refsFor(owner).reloadRemotes();
    void refsFor(owner).reloadStashes();
    void refsFor(owner).reloadWorktrees();
    void statusFor(owner).refresh()
      .then(() => {
        const hasChanges = statusFor(owner).files.length > 0;
        if (owner.isCurrent(gen) && graph.selection.kind === 'none' && hasChanges) graph.selectWip();
      })
      .catch((e) => console.error("[gitmini] first status of a new tab failed", e));
    void undoFor(owner).peekNow();
    void this.refreshRecents();
    this.persist();
  }

  activate(owner: Session): boolean {
    if (!this.tabs.includes(owner) || dialogStack.top) return false;
    if (owner !== activeSession.current) {
      const ui = uiFor(activeSession.current);
      ui.contextMenu = null;
      ui.popover = null;
      ui.paletteOpen = false;
      statusFor(activeSession.current).deactivate();
      activeSession.current = owner;
    }
    statusFor(owner).activate();
    owner.attention = false;
    document.title = t('app.windowTitle', { name: owner.info?.name ?? '' });
    this.syncTitle(owner.repoId);
    this.persist();
    return true;
  }

  cycle(direction: number): void {
    if (this.tabs.length < 2) return;
    const i = this.tabs.indexOf(activeSession.current);
    this.activate(this.tabs[(i + direction + this.tabs.length) % this.tabs.length]!);
  }

  /** Looks for the picture of the project for its tab; a failure or nothing found leaves the letter. */
  private async loadIcon(owner: Session, gen: number, repoId: number): Promise<void> {
    try {
      const icon = await commands.repoIcon({ repoId });
      if (owner.isCurrent(gen)) owner.icon = icon;
    } catch (e) {
      // The tab keeps its letter; the error goes to the central handler without a toast.
      reportError(e, { repoId, command: 'repo_icon', quiet: true });
    }
  }

  async close(owner: Session = activeSession.current): Promise<void> {
    if (opFor(owner).busy || this.opening) return;
    const id = owner.repoId ?? owner.info?.id ?? null;
    const index = this.tabs.indexOf(owner);
    const wasActive = owner === activeSession.current;
    owner.end();
    owner.info = null;
    owner.icon = null;
    owner.missing = false;
    graphFor(owner).onIndexComplete(null);
    for (const store of owner.stores.values()) {
      (store as { reset?: () => void }).reset?.call(store);
    }
    uiFor(owner).resetForRepo();
    this.tabs = this.tabs.filter((tab) => tab !== owner);
    if (wasActive) {
      closeAllDialogs();
      const next = this.tabs[Math.min(Math.max(index, 0), this.tabs.length - 1)];
      if (next) this.activate(next);
      else {
        activeSession.current = new Session();
        document.title = t('app.title');
        this.syncTitle(null);
      }
    }
    this.persist();
    if (id !== null) {
      try { await commands.repoClose({ repoId: id }); }
      catch (e) { reportError(e, { command: 'repo_close', quiet: true }); }
    }
    await this.refreshRecents();
  }

  private syncTitle(repoId: number | null): void {
    // Serialize rapid switches: a late IPC call cannot overwrite a newer title.
    this.#title = this.#title.then(() => commands.repoActivate({ repoId })).then(() => undefined)
      .catch((e) => { reportError(e, { command: 'repo_activate', quiet: true }); });
  }

  persist(): void {
    if (this.restoring) return;
    void app.set('workspace.tabs', {
      paths: this.tabs.flatMap((tab) => tab.info ? [tab.info.workdir] : []),
      activePath: activeSession.current.info?.workdir ?? null,
    });
  }

  async restore(saved: TabsSetting | null, initialPath: string | null): Promise<void> {
    this.restoring = true;
    const paths = [...new Set(saved?.paths ?? [])];
    if (initialPath && !paths.includes(initialPath)) paths.push(initialPath);
    const preferred = initialPath ?? saved?.activePath ?? paths[0] ?? null;
    let failures: string[];
    try {
      const opened = await this.#openSaved(openingOrder(paths, preferred), paths.length);
      failures = opened.failures;
      // Opening the active tab first must not change the saved visual order.
      const rank = (tab: Session): number => opened.positions.get(tab.info!.workdir) ?? paths.length;
      this.tabs = [...this.tabs].sort((a, b) => rank(a) - rank(b));
      this.openError = null;
    } finally {
      this.restoring = false;
      this.persist();
    }
    if (failures.length) toast.info(t('tabs.restoreFailed', { paths: failures.join('\n') }));
  }

  /**
   * Opens the saved paths one after the other (each `open` refuses to run while another one is in progress, and the
   * first success becomes the active tab). Returns the paths that failed, and the saved rank of each tab that opened.
   */
  async #openSaved(
    order: readonly SavedPath[], unsaved: number,
  ): Promise<{ failures: string[]; positions: Map<string, number> }> {
    const failures: string[] = [];
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- temporary startup ordering, never rendered
    const positions = new Map<string, number>();
    for (const { path, rank } of order) {
      if (!await this.open(path, { activate: this.tabs.length === 0, restoring: true })) failures.push(path);
      else {
        // repo_open also resolves aliases; order by the canonical path it returned.
        const canonical = this.#lastOpenedPath;
        if (canonical) positions.set(canonical, Math.min(positions.get(canonical) ?? unsaved, rank));
      }
    }
    return { failures, positions };
  }

  /** Test teardown: discard every session, including inactive timers. */
  reset(): void {
    for (const owner of new Set([...this.tabs, activeSession.current])) {
      owner.end();
      for (const store of owner.stores.values()) {
        const reset = (store as { reset?: () => void }).reset;
        reset?.call(store);
      }
    }
    this.tabs = [];
    activeSession.current = new Session();
    this.openError = null;
    this.opening = false;
    this.attempted = false;
    this.restoring = false;
    this.#plainFolder = null;
    this.recents = [];
  }
}

export const repo = new RepoStore();
setTabActivator((owner) => repo.activate(owner));
export const repoFor = (owner: Session): RepoView => new RepoView(owner);
