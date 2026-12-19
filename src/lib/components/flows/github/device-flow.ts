// Device Flow (RFC 8628, 10 §GitHub : connection): `github-login-dialog` state machine and poll loop.
// The BACKEND is waiting for `lastPoll + interval`: the front chains the `github_login_poll` without any delay.
import type { GithubLoginPoll, GithubLoginStart } from '$lib/ipc/types';

export type LoginState = 'starting' | 'waiting' | 'success' | 'expired' | 'denied' | 'error';

export type LoginEvent =
  | { type: 'started' }
  | { type: 'start-failed' }
  | { type: 'poll'; status: GithubLoginPoll['status'] }
  | { type: 'poll-failed' };

/** State a poll answer leads to (the backend asks for a slower rhythm with `slow-down`, the wait goes on). */
const POLL_STATE: Record<GithubLoginPoll['status'], LoginState> = {
  pending: 'waiting',
  'slow-down': 'waiting',
  success: 'success',
  expired: 'expired',
  denied: 'denied',
};

/** Transition table of 10: any torque (state, event) absent leaves the state unchanged. */
export function nextLoginState(state: LoginState, ev: LoginEvent): LoginState {
  switch (state) {
    case 'starting':
      if (ev.type === 'started') return 'waiting';
      if (ev.type === 'start-failed') return 'error';
      return state;
    case 'waiting':
      if (ev.type === 'poll-failed') return 'error';
      return ev.type === 'poll' ? POLL_STATE[ev.status] : state;
    default:
      return state;
  }
}

/** Terminal states: the poll loop stops. `expired`, `denied` and `error` offer `github-login-retry-btn`. */
export function isTerminalLoginState(state: LoginState): boolean {
  return state !== 'starting' && state !== 'waiting';
}

export function canRetryLogin(state: LoginState): boolean {
  return state === 'expired' || state === 'denied' || state === 'error';
}

export interface DeviceFlowIo {
  start(): Promise<GithubLoginStart>;
  poll(loginId: string): Promise<GithubLoginPoll>;
  /** True after `github-login-cancel-btn` or closing: the loop stops, the in-flight poll result is ignored. */
  cancelled(): boolean;
  onStarted(start: GithubLoginStart): void;
  onState(state: LoginState, detail: { login?: string | null; message?: string }): void;
  /** Authority completed on github.com after cancellation: the backend kept the token, the store must follow. */
  onLateSuccess?(login: string | null): void;
  /**
   * The backend is already waiting for `interval` (≥ 1 s): this delay does not add anything in practice, it prevents
   * only a tight loop if an answer returned instantly. Default 150 ms; `0` disables (state machine tests).
   */
  minPollGapMs?: number;
  sleep?(ms: number): Promise<void>;
}

const DEFAULT_MIN_POLL_GAP_MS = 150;
const defaultSleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

function messageOf(e: unknown): string {
  if (e && typeof e === 'object' && 'message' in e && typeof (e as { message: unknown }).message === 'string') {
    return (e as { message: string }).message;
  }
  return String(e);
}

/** Moves to the failure state of `event`, and reports it unless the user cancelled in the meantime. */
function failFlow(io: DeviceFlowIo, state: LoginState, event: LoginEvent, cause: unknown): LoginState {
  const next = nextLoginState(state, event);
  if (!io.cancelled()) io.onState(next, { message: messageOf(cause) });
  return next;
}

/** Waits out what is left of the minimal gap since `polledAt`, so that an instant answer cannot make a tight loop. */
function pacer(io: DeviceFlowIo): (polledAt: number) => Promise<void> {
  const minGap = io.minPollGapMs ?? DEFAULT_MIN_POLL_GAP_MS;
  const sleep = io.sleep ?? defaultSleep;
  return async (polledAt) => {
    const wait = minGap - (Date.now() - polledAt);
    if (wait > 0) await sleep(wait);
  };
}

/**
 * Chained polls until a terminal state. The loop is sequential on purpose: each `github_login_poll` waits for the
 * backend's interval, and the next one may only start once the previous answer has been handled.
 */
async function pollUntilTerminal(io: DeviceFlowIo, initial: LoginState, loginId: string): Promise<LoginState> {
  let state = initial;
  const pause = pacer(io);
  while (state === 'waiting') {
    let p: GithubLoginPoll;
    const polledAt = Date.now();
    try {
      p = await io.poll(loginId);
    } catch (e) {
      return failFlow(io, state, { type: 'poll-failed' }, e);
    }
    if (io.cancelled()) {
      if (p.status === 'success') io.onLateSuccess?.(p.login ?? null);
      return state;
    }
    state = nextLoginState(state, { type: 'poll', status: p.status });
    io.onState(state, { login: p.login ?? null });
    if (state === 'waiting') await pause(polledAt);
  }
  return state;
}

/** Runs full stream: `starting` → `waiting` (code display, chained pollution) → terminal status. */
export async function driveDeviceFlow(io: DeviceFlowIo): Promise<LoginState> {
  let state: LoginState = 'starting';
  io.onState(state, {});
  let started: GithubLoginStart;
  try {
    started = await io.start();
  } catch (e) {
    return failFlow(io, state, { type: 'start-failed' }, e);
  }
  if (io.cancelled()) return state;
  state = nextLoginState(state, { type: 'started' });
  io.onStarted(started);
  io.onState(state, {});
  return pollUntilTerminal(io, state, started.loginId);
}
