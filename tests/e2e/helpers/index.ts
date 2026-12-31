// API public harness for specs, `*.setup.ts` and tests/perf:
//
//   import { currentSession, restartApp, type SetupFn } from '../helpers';
//
// The interface helpers (by data-testid) live in tests/support/ui.ts, those of the graph in tests/support/graph.ts;
// `tid` and `waitForTestId` are also re-exported here for testing/perf.

export { currentSession, maybeSession, restartApp, type RestartOptions } from './app';
export { readOpenedUrls } from './session';
export { gitAsync, type GitAsyncResult } from './git-async';
export { appConfigDir } from './paths';
export { parseSpec } from './spec-name';
export type { Session, SetupContext, SetupFn, SetupResult, Mode, SpecInfo } from './types';
export { tid, waitForTestId } from '../../support/ui';

import type { GithubMock } from '../../support/github-mock/index.mjs';
import { currentSession } from './app';
import { firstMock } from './session';

/**
 * The GitHub mock started with the `setup` of the current session (journal: `currentMock.calls`). It runs in the worker:
 * any git command that speaks to him starts with `gitAsync` (never `git` / `fx.git`, synchronous).
 */
export function currentMock(): GithubMock {
  return firstMock(currentSession());
}
