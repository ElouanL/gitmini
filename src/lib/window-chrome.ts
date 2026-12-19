// The window's chrome. On the macOS desktop app the window has no title bar of its own (src-tauri/src/lib.rs: overlay style): the
// traffic lights sit in the row of the repository tabs, which leaves room for them and drags the window by its empty space.
// Windows, Linux, the browser and the demo keep what they have.
import { isMac } from '$lib/actions/shortcuts';
import { getTransport } from '$lib/ipc/transport';

/** Left room the tab strip leaves for the traffic lights (3 buttons at x = 16, then a gap). */
export const TRAFFIC_LIGHTS_ROOM = 84;

export function overlayTitleBar(): boolean {
  return getTransport().kind === 'tauri' && isMac();
}
