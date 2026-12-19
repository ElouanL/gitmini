<script lang="ts">
  // The loader of a tab: a ring that turns while the length of the work is unknown, and fills as it becomes known.
  let { percent = null, size = 16, label = '' }: { percent?: number | null; size?: number; label?: string } = $props();

  const RADIUS = 9;
  const CIRCUMFERENCE = 2 * Math.PI * RADIUS;
  const known = $derived(percent !== null && Number.isFinite(percent));
  const filled = $derived(known ? (Math.min(100, Math.max(0, percent ?? 0)) / 100) * CIRCUMFERENCE : 0);
</script>

<svg
  class="ring"
  class:known
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke-width="2.6"
  stroke-linecap="round"
  role="progressbar"
  aria-label={label}
  aria-valuemin="0"
  aria-valuemax="100"
  aria-valuenow={known ? Math.round(percent ?? 0) : undefined}
>
  <circle class="track" cx="12" cy="12" r={RADIUS} />
  <circle class="arc" cx="12" cy="12" r={RADIUS} stroke-dasharray={known ? `${filled} ${CIRCUMFERENCE}` : undefined} />
</svg>

<style>
  .ring {
    flex: none;
    display: block;
  }
  .track {
    stroke: var(--border);
  }
  .arc {
    stroke: var(--accent);
    transform-origin: 12px 12px;
  }
  /* Length unknown: an arc that turns, stretching and shrinking as it goes. */
  .ring:not(.known) .arc {
    stroke-dasharray: 10 47;
    animation:
      ring-turn 1.1s linear infinite,
      ring-breathe 1.6s ease-in-out infinite;
  }
  /* Length known: it starts at the top and the arc grows to the right. */
  .ring.known .arc {
    transform: rotate(-90deg);
    transition: stroke-dasharray var(--duration-enter) var(--ease-out);
  }
  @keyframes ring-turn {
    to {
      transform: rotate(360deg);
    }
  }
  @keyframes ring-breathe {
    0%,
    100% {
      stroke-dasharray: 8 49;
    }
    50% {
      stroke-dasharray: 30 27;
    }
  }
</style>
