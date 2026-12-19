import { describe, expect, it } from 'vitest';
import { label } from '../test-utils';
import { layoutLabels } from '../model/labels';
import { RefStack } from './ref-stack';

describe('RefStack: the labels that do not fit, stacked over the line', () => {
  const layout = layoutLabels([label('main', 'local', true), label('origin/main', 'remote'), label('feature', 'local'), label('v1', 'tag')]);
  const make = () => {
    const el = document.createElement('div');
    el.hidden = true;
    return { el, stack: new RefStack(el) };
  };
  const names = (el: HTMLElement) => [...el.querySelectorAll<HTMLElement>('[data-testid="graph-ref-label"]')].filter((e) => !e.hidden).map((e) => e.dataset.ref);

  it('shows every label, the first one first, at the position it is given', () => {
    const { el, stack } = make();
    stack.open(layout.all, 3, { top: 56, left: 12 });
    expect(stack.isOpen).toBe(true);
    expect(el.style.top).toBe('56px');
    expect(el.style.left).toBe('12px');
    expect(names(el)).toEqual(['refs/heads/main', 'refs/remotes/origin/main', 'refs/heads/feature', 'refs/tags/v1']);
    // main and its upstream are one label: the first of the list, as in the line.
    expect(el.querySelectorAll('.gr-pill:not([hidden])')).toHaveLength(3);
  });

  it('reuses its pills and hides the extra ones when a shorter list comes next', () => {
    const { el, stack } = make();
    stack.open(layout.all, 3, { top: 0, left: 0 });
    const count = el.children.length;
    stack.open(layout.all.slice(0, 1), 3, { top: 0, left: 0 });
    expect(el.children.length).toBe(count);
    expect(names(el)).toEqual(['refs/heads/main', 'refs/remotes/origin/main']);
  });

  it('closes by hiding, without removing its nodes', () => {
    const { el, stack } = make();
    stack.open(layout.all, 3, { top: 0, left: 0 });
    const count = el.children.length;
    stack.close();
    expect(stack.isOpen).toBe(false);
    expect(el.children.length).toBe(count);
  });
});
