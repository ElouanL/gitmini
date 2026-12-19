// The labels of a row that do not fit, stacked one under the other over the list while the pointer rests on the
// "+n" badge. The element is created once with the view (`hidden` toggles it): opening it is not a scroll mutation,
// and it is closed as soon as the list scrolls. It reuses the pool's pills, so every label keeps its `data-ref`, its
// menu, its double click and its drag.
import type { Pill } from '../model/labels';
import { bindPill, makePill, type PillEl } from './pool';

export class RefStack {
  readonly #pills: PillEl[] = [];
  readonly el: HTMLElement;

  constructor(el: HTMLElement) {
    this.el = el;
  }

  get isOpen(): boolean {
    return !this.el.hidden;
  }

  /** Shows `pills` at `at` (pixels, in the coordinates of the stage). The first pill lands where it was in the line. */
  open(pills: readonly Pill[], color: number, at: { top: number; left: number }): void {
    const doc = this.el.ownerDocument;
    while (this.#pills.length < pills.length) {
      const pill = makePill(doc);
      this.#pills.push(pill);
      this.el.appendChild(pill.root);
    }
    this.#pills.forEach((pill, i) => bindPill(pill, pills[i] ?? null, color));
    this.el.style.top = `${at.top}px`;
    this.el.style.left = `${at.left}px`;
    this.el.hidden = false;
  }

  close(): void {
    this.el.hidden = true;
  }
}
