// Branch drag and drop, ref to ref, by Pointer Events: never the HTML5 Drag and Drop API (WebDriver does not
// drive it under WebKitGTK / WebView2). The listeners sit at document level: a source is any element carrying
// `data-ref="refs/heads/..."` or `data-ref="refs/remotes/..."` and one of the identifiers listed in
// SOURCE_SELECTOR (graph label, `sidebar-branch-item`, `sidebar-remote-branch-item`), so the sidebar does not
// have to cooperate. The state machine lives in model/dnd.ts.
//
// The drag starts after the pointer moved 4 px with the button pressed, and a ghost follows the cursor. The
// pointer is captured on a stable element (the graph viewport, whose rows are recycled). The graph scrolls
// automatically within 40 px of an edge, Escape cancels, and dropping outside any target has no effect. The drag
// does not start while a write is in flight or while a state-changing operation is in progress.
import { op } from '$lib/stores/op.svelte';
import { refs } from '$lib/stores/refs.svelte';
import { repo } from '$lib/stores/repo.svelte';
import { ui } from '$lib/stores/ui.svelte';
import { dnd } from './dnd.svelte';
import {
  IDLE, autoScrollSpeed, canStartDrag, cancel, isDragging, move, parseDragRef, press, release,
  type DragRef, type DragState, type PointerPoint,
} from './model/dnd';

const SOURCE_SELECTOR =
  '[data-testid="graph-ref-label"], [data-testid="sidebar-branch-item"], [data-testid="sidebar-remote-branch-item"]';
const VIEWPORT_SELECTOR = '[data-testid="graph-viewport"]';
/** Distance (px) between the cursor and the top left corner of the ghost. */
const GHOST_OFFSET = 12;

function refOf(el: Element | null): DragRef | null {
  const src = el?.closest?.(SOURCE_SELECTOR) ?? null;
  return parseDragRef(src?.getAttribute('data-ref'));
}

function pointOf(e: PointerEvent): PointerPoint {
  return { pointerId: e.pointerId, x: e.clientX, y: e.clientY };
}

/** Runs a pointer-capture call; `false` when the browser refuses it (synthetic pointer, capture already gone). */
function attempt(call: () => void): boolean {
  try {
    call();
    return true;
  } catch {
    return false;
  }
}

class BranchDnd {
  readonly #doc: Document;
  readonly #rootClasses: DOMTokenList;
  #state: DragState = IDLE;
  #ghost: HTMLElement | null = null;
  #targetEl: Element | null = null;
  #captureEl: Element | null = null;
  #pointer = { x: 0, y: 0 };
  #raf = 0;

  constructor(doc: Document) {
    this.#doc = doc;
    this.#rootClasses = doc.documentElement.classList;
  }

  /** Starts listening for a press; returns the function that stops everything. */
  install(): () => void {
    this.#doc.addEventListener('pointerdown', this.#onDown, true);
    return () => {
      this.#doc.removeEventListener('pointerdown', this.#onDown, true);
      this.#cleanup();
      this.#state = IDLE;
    };
  }

  #targetAt(x: number, y: number): { ref: DragRef; el: Element } | null {
    const src = this.#doc.elementFromPoint(x, y)?.closest?.(SOURCE_SELECTOR) ?? null;
    const ref = parseDragRef(src?.getAttribute('data-ref'));
    return src && ref ? { ref, el: src } : null;
  }

  #setTarget(el: Element | null): void {
    if (el === this.#targetEl) return;
    this.#targetEl?.removeAttribute('data-drop-target');
    this.#targetEl = el;
    el?.setAttribute('data-drop-target', 'true');
  }

  #refresh(at: PointerPoint): void {
    const before = this.#state;
    const hit = before.phase === 'pressed' || before.phase === 'dragging' ? this.#targetAt(at.x, at.y) : null;
    const next = move(before, at, hit?.ref ?? null);
    this.#state = next;
    if (next.phase !== 'dragging') return;
    if (before.phase !== 'dragging') this.#startDrag(next.pointerId, next.src.name);
    this.#setTarget(next.target ? (hit?.el ?? null) : null);
    this.#moveGhost();
  }

  /**
   * The pointer is captured only here, once the drag has started: captured from the press, it would divert the
   * `click` of a plain click on a label (the `click` target would become the capturing element). The element
   * is stable because the rows of the graph are recycled.
   */
  #startDrag(pointerId: number, name: string): void {
    const captureEl = this.#viewportEl() ?? this.#doc.body;
    // A synthetic pointer cannot be captured: the document listeners are enough, so no capture is held.
    this.#captureEl = attempt(() => captureEl.setPointerCapture?.(pointerId)) ? captureEl : null;
    const ghost = this.#doc.createElement('div');
    ghost.className = 'gr-ghost';
    ghost.setAttribute('data-testid', 'graph-drag-ghost');
    ghost.setAttribute('aria-hidden', 'true');
    ghost.textContent = name;
    this.#doc.body.appendChild(ghost);
    this.#ghost = ghost;
    this.#rootClasses.add('gr-dragging');
    this.#tickAutoScroll();
  }

  #moveGhost(): void {
    const { x, y } = this.#pointer;
    if (this.#ghost) this.#ghost.style.transform = `translate(${x + GHOST_OFFSET}px, ${y + GHOST_OFFSET}px)`;
  }

  #viewportEl(): HTMLElement | null {
    return this.#doc.querySelector<HTMLElement>(VIEWPORT_SELECTOR);
  }

  #tickAutoScroll(): void {
    if (this.#raf) return;
    this.#raf = requestAnimationFrame(() => {
      this.#raf = 0;
      if (!isDragging(this.#state)) return;
      this.#autoScrollOnce();
      this.#tickAutoScroll();
    });
  }

  /** Scrolls the viewport by one frame when the pointer sits near its top or bottom edge. */
  #autoScrollOnce(): void {
    const vp = this.#viewportEl();
    if (!vp) return;
    const { x, y } = this.#pointer;
    const r = vp.getBoundingClientRect();
    const speed = x >= r.left && x <= r.right ? autoScrollSpeed(y, r.top, r.bottom) : 0;
    if (speed === 0) return;
    vp.scrollTop += speed;
    // The content scrolls under the pointer: the target changes without the pointer moving.
    if (this.#state.phase === 'dragging') this.#refresh({ pointerId: this.#state.pointerId, x, y });
  }

  #cleanup(): void {
    this.#ghost?.remove();
    this.#ghost = null;
    this.#setTarget(null);
    this.#rootClasses.remove('gr-dragging');
    if (this.#raf) cancelAnimationFrame(this.#raf);
    this.#raf = 0;
    this.#doc.removeEventListener('pointermove', this.#onMove, true);
    this.#doc.removeEventListener('pointerup', this.#onUp, true);
    this.#doc.removeEventListener('pointercancel', this.#onCancel, true);
    this.#doc.removeEventListener('keydown', this.#onKey, true);
    this.#captureEl = null;
  }

  /** A `click` follows the release of a drag: it is absorbed (it must not select or open a menu). */
  #swallowClick(): void {
    const doc = this.#doc;
    const absorb = (ev: Event): void => {
      ev.stopPropagation();
      ev.preventDefault();
    };
    doc.addEventListener('click', absorb, { capture: true, once: true });
    setTimeout(() => doc.removeEventListener('click', absorb, true), 0);
  }

  #openDropMenu(dropped: Extract<DragState, { phase: 'dropped' }>): void {
    if (!ui.centerIsGraph) ui.closeCenter();
    const head = refs.head ?? repo.head ?? { branch: null, detached: false };
    const at = { x: dropped.x, y: dropped.y };
    dnd.open(dropped.src, dropped.dst, at, { branch: head.branch, detached: head.detached });
  }

  #onMove = (e: PointerEvent): void => {
    this.#pointer = { x: e.clientX, y: e.clientY };
    this.#refresh(pointOf(e));
  };

  #onUp = (e: PointerEvent): void => {
    const wasDragging = this.#state.phase === 'dragging';
    const hit = wasDragging ? this.#targetAt(e.clientX, e.clientY) : null;
    const next = release(this.#state, pointOf(e), hit?.ref ?? null);
    const captureEl = this.#captureEl;
    // Releasing can fail when the capture is already gone: nothing is left to undo in that case.
    attempt(() => captureEl?.releasePointerCapture?.(e.pointerId));
    this.#cleanup();
    this.#state = IDLE;
    if (wasDragging) this.#swallowClick();
    if (next.phase === 'dropped') this.#openDropMenu(next);
  };

  #onCancel = (): void => {
    this.#cleanup();
    this.#state = cancel(this.#state);
  };

  #onKey = (e: KeyboardEvent): void => {
    const phase = this.#state.phase;
    if (e.key !== 'Escape' || (phase !== 'pressed' && phase !== 'dragging')) return;
    e.preventDefault();
    e.stopPropagation();
    this.#onCancel();
  };

  #onDown = (e: PointerEvent): void => {
    if (e.button !== 0 || !e.isPrimary || dnd.menu) return;
    const src = refOf(e.target as Element | null);
    if (!src) return;
    if (!canStartDrag({ busy: op.busy, opInProgress: op.state !== null })) return;
    this.#pointer = { x: e.clientX, y: e.clientY };
    this.#state = press(IDLE, src, pointOf(e), true);
    this.#doc.addEventListener('pointermove', this.#onMove, true);
    this.#doc.addEventListener('pointerup', this.#onUp, true);
    this.#doc.addEventListener('pointercancel', this.#onCancel, true);
    this.#doc.addEventListener('keydown', this.#onKey, true);
  };
}

export function installBranchDnd(doc: Document = document): () => void {
  return new BranchDnd(doc).install();
}
