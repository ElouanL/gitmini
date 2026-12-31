// Formatage d'affichage (dates relatives, SHA courts).
const rtf = typeof Intl !== 'undefined' ? new Intl.RelativeTimeFormat('en', { numeric: 'auto' }) : null;

export function shortOid(oid: string | null | undefined, n = 7): string {
  return oid ? oid.slice(0, n) : '';
}

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
// Differences (in seconds) below each limit are read in seconds, minutes, hours, days, then months; beyond, in years.
const UNTIL_NOW = 45;
const UNTIL_MINUTES = 45 * MINUTE;
const UNTIL_HOURS = 22 * HOUR;
const UNTIL_DAYS = 26 * DAY;
const UNTIL_MONTHS = 320 * DAY;

/** "two hours ago", "yesterday"... since a date in epoch seconds (UTC). */
export function formatRelative(epochSeconds: number, now: number = Date.now()): string {
  const diff = Math.round(epochSeconds - now / 1000);
  const abs = Math.abs(diff);
  if (!rtf) return new Date(epochSeconds * 1000).toLocaleString('en-US');
  if (abs < UNTIL_NOW) return rtf.format(0, 'second');
  if (abs < UNTIL_MINUTES) return rtf.format(Math.round(diff / MINUTE), 'minute');
  if (abs < UNTIL_HOURS) return rtf.format(Math.round(diff / HOUR), 'hour');
  if (abs < UNTIL_DAYS) return rtf.format(Math.round(diff / DAY), 'day');
  if (abs < UNTIL_MONTHS) return rtf.format(Math.round(diff / (30 * DAY)), 'month');
  return rtf.format(Math.round(diff / (365 * DAY)), 'year');
}

export function formatDate(epochSeconds: number): string {
  return new Date(epochSeconds * 1000).toLocaleString('en-US', { dateStyle: 'medium', timeStyle: 'short' });
}
