// Global keyboard dispatcher (03 "Keyboard"). Connected once to `window` (App.svelte).
// A component that handles a key itself calls `preventDefault`, and the dispatcher then ignores it.
// Escape closes the first open layer, in order: context menu, palette, popover, dialog, graph search, central view
// (diff), drawer. An open dialog is modal, so no other global shortcut works. No single letter is global: `Mod+Z` only
// acts outside text fields.
import { dialogStack } from '../dialogs/stack.svelte';
import { lifecycle } from '../lifecycle.svelte';
import { closeContextMenu } from '../menus/registry';
import { repo } from '../stores/repo.svelte';
import { graph } from '../stores/graph.svelte';
import { ui } from '../stores/ui.svelte';
import { runAction } from './registry';
import { isTextInput, listShortcuts, matchesKeys, type ShortcutDef } from './shortcuts';

/** Close the first open layer (Echap). Returns `true` if something has been closed. */
function closeTopLayer(): boolean {
  if (ui.contextMenu) {
    closeContextMenu();
    return true;
  }
  if (ui.paletteOpen) {
    ui.paletteOpen = false;
    return true;
  }
  if (ui.popover) {
    ui.closePopover();
    return true;
  }
  if (dialogStack.top) {
    dialogStack.closeTop();
    return true;
  }
  if (graph.searchOpen) {
    graph.searchOpen = false;
    return true;
  }
  // Closes the author filter popover only: the filter stays in force and the rows stay dimmed (its "Clear filter" drops
  // it).
  if (graph.filterOpen) {
    graph.closeFilter();
    return true;
  }
  if (!ui.centerIsGraph) {
    ui.closeCenter();
    return true;
  }
  if (ui.drawer) {
    ui.closeDrawer();
    return true;
  }
  return false;
}

/** `Ctrl+Tab` / `Ctrl+Shift+Tab` move through the tabs. Returns `true` if the key was one of them. */
function cycleTabs(e: KeyboardEvent): boolean {
  if (e.key !== 'Tab' || !e.ctrlKey || e.metaKey || e.altKey) return false;
  e.preventDefault();
  repo.cycle(e.shiftKey ? -1 : 1);
  return true;
}

/** The first shortcut of the table that this key press triggers right now, if any. */
function triggeredShortcut(e: KeyboardEvent): ShortcutDef | undefined {
  const textTarget = isTextInput(e.target);
  return listShortcuts().find((s) =>
    matchesKeys(e, s.keys)
    && !(s.when === 'outside-text' && textTarget)
    // Open palette: only its own shortcut (closure) acts.
    && !(ui.paletteOpen && s.commandId !== 'palette.open'));
}

export function handleGlobalKeydown(e: KeyboardEvent): void {
  if (lifecycle.updating) { e.preventDefault(); return; }
  if (e.defaultPrevented || e.isComposing) return;

  if (e.key === 'Escape') {
    if (closeTopLayer()) e.preventDefault();
    return;
  }

  // A dialogue is modal: neither global shortcut nor palette.
  if (dialogStack.top || cycleTabs(e)) return;

  const shortcut = triggeredShortcut(e);
  if (!shortcut) return;
  e.preventDefault();
  void runAction(shortcut.commandId);
}
