import { afterEach, describe, expect, it, vi } from 'vitest';
import { setTransport, type Transport } from '$lib/ipc/transport';
import { overlayTitleBar } from './window-chrome';

const transport = (kind: Transport['kind']): Transport => ({ kind, invoke: async () => ({}), listen: async () => () => {} }) as unknown as Transport;

describe('window chrome: the title bar is only taken over by the macOS desktop app', () => {
  afterEach(() => {
    setTransport(null);
    vi.unstubAllGlobals();
  });

  it('is on for the desktop app on a Mac', () => {
    vi.stubGlobal('navigator', { platform: 'MacIntel', userAgent: 'Mac' });
    setTransport(transport('tauri'));
    expect(overlayTitleBar()).toBe(true);
  });

  it('is off on Windows and Linux, in the browser bridge and in the demo', () => {
    vi.stubGlobal('navigator', { platform: 'Win32', userAgent: 'Windows' });
    setTransport(transport('tauri'));
    expect(overlayTitleBar()).toBe(false);
    vi.stubGlobal('navigator', { platform: 'MacIntel', userAgent: 'Mac' });
    setTransport(transport('http'));
    expect(overlayTitleBar()).toBe(false);
    setTransport(transport('mock'));
    expect(overlayTitleBar()).toBe(false);
  });
});
