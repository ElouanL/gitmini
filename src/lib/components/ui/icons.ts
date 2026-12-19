// Icons (gray 24×24, stroke) drawn for gitmini. One single line per icon: `<Icon name="…" />`.
export const ICONS = {
  fetch: 'M20 11a8 8 0 0 0-14.5-4.5L4 8 M4 4v4h4 M4 13a8 8 0 0 0 14.5 4.5L20 16 M20 20v-4h-4',
  pull: 'M12 4v12 M7 11l5 5 5-5 M5 20h14',
  push: 'M12 20V8 M7 13l5-5 5 5 M5 4h14',
  branch: 'M6 3v12 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M21 6a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M18 9a9 9 0 0 1-9 9',
  // Stash and pop are one inbox tray: the changes go down into it, and come back up out of it.
  stash: 'M4 13h4l1 2h6l1-2h4 M4 13v6h16v-6 M12 3v8 M8.5 7.5L12 11l3.5-3.5',
  pop: 'M4 13h4l1 2h6l1-2h4 M4 13v6h16v-6 M12 11V3 M8.5 6.5L12 3l3.5 3.5',
  filter: 'M3 5h18l-7 8v6l-4 2v-8z',
  search: 'M11 4a7 7 0 1 1 0 14 7 7 0 0 1 0-14z M16 16l5 5',
  palette: 'M4 5h16v14H4z M7 10l3 2-3 2 M12 15h5',
  user: 'M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8z M4 21a8 8 0 0 1 16 0',
  settings: 'M4 7h9 M17 7h3 M15 5v4 M4 12h3 M11 12h9 M9 10v4 M4 17h9 M17 17h3 M15 15v4',
  undo: 'M9 14L4 9l5-5 M4 9h10a6 6 0 0 1 0 12h-3',
  history: 'M3 12a9 9 0 1 0 3-6.7L3 8 M3 3v5h5 M12 7v5l3 2',
  'chevron-down': 'M6 9l6 6 6-6',
  'arrow-up': 'M12 19V5 M6 11l6-6 6 6',
  'arrow-down': 'M12 5v14 M6 13l6 6 6-6',
  'chevron-right': 'M9 6l6 6-6 6',
  folder: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  // A worktree is a tree of the repository; the main one is the house it grew from.
  worktree: 'M12 3l-4 5h2.5L7 13h3l-4 5h12l-4-5h3l-3.5-5H16z M12 18v3',
  'worktree-main': 'M3 11l9-8 9 8 M5 9.5V21h14V9.5 M10 21v-6h4v6',
  plus: 'M12 5v14 M5 12h14',
  x: 'M6 6l12 12 M18 6L6 18',
  check: 'M5 12l5 5 9-10',
  tag: 'M3 12V4h8l10 10-8 8z M7.5 8.5h.01',
  cloud: 'M7 18a4 4 0 0 1-.5-7.97A6 6 0 0 1 18 9.5 4.25 4.25 0 0 1 17.5 18z',
  'panel-left': 'M3 5h18v14H3z M9 5v14',
  'panel-right': 'M3 5h18v14H3z M15 5v14',
  alert: 'M12 3l10 18H2z M12 10v5 M12 18h.01',
  lock: 'M7 11V8a5 5 0 0 1 10 0v3 M5 11h14v10H5z',
  info: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z M12 11v5 M12 8h.01',
  copy: 'M9 9h11v11H9z M5 15V4h11',
  // A circle with the square inside it: a lone hollow square looked like a missing character.
  stop: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0z M10 10h4v4h-4z',
  commit: 'M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M3 12h6 M15 12h6',
  edit: 'M4 20h4L19 9l-4-4L4 16z M13.5 6.5l4 4',
  merge: 'M6 3v12 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M21 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M6 9a9 9 0 0 0 9 9',
} as const;

export type IconName = keyof typeof ICONS;
