<script lang="ts">
  import { captureStores } from '$lib/stores/context';
  const { graph } = captureStores();
  // 3 panel window (03): toolbar (44 px), sidebar (240 px, 180–400), central area, right panel (360 px, 280–600).
  // `layout-splitter-left` / `layout-splitter-right` separators, widths persisted in the global `layout` setting.
  // The right panel is always docked beside the central area, whatever the window width: only `layout.rightCollapsed` hides it.
  import { app } from '$lib/stores/app.svelte';

  import { updateCommitGraphHint } from '$lib/stores/wiring';
  import OpBanner from '../banner/OpBanner.svelte';
  import Sidebar from '../sidebar/Sidebar.svelte';
  import Toolbar from '../toolbar/Toolbar.svelte';
  import CenterArea from './CenterArea.svelte';
  import HintBanners from './HintBanners.svelte';
  import RightPanel from './RightPanel.svelte';
  import Splitter from './Splitter.svelte';

  const layout = $derived(app.layout);

  // commit-graph Tip: More than 50,000 commits without commit-graph.
  $effect(() => {
    void graph.total;
    updateCommitGraphHint();
  });

  const showLeft = $derived(!layout.leftCollapsed);
  const dockRight = $derived(!layout.rightCollapsed);
</script>

<div class="shell" data-testid="layout" style:--left-w="{layout.left}px" style:--right-w="{layout.right}px">
  <Toolbar />
  <div class="body">
    {#if showLeft}
      <aside class="left" data-zone="sidebar" data-testid="layout-left" tabindex="-1">
        <Sidebar />
      </aside>
      <Splitter side="left" />
    {/if}

    <main class="center" data-zone="graph" data-testid="layout-center" tabindex="-1">
      <OpBanner />
      <HintBanners />
      <CenterArea />
    </main>

    {#if dockRight}
      <Splitter side="right" />
      <aside class="right" data-zone="right" data-testid="layout-right" tabindex="-1">
        <RightPanel />
      </aside>
    {/if}
  </div>
</div>

<style>
  .shell {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 960px;
    min-height: 0;
    background: var(--bg);
  }
  .body {
    position: relative;
    display: flex;
    flex: 1;
    min-height: 0;
  }
  .left {
    flex: none;
    width: var(--left-w);
    min-width: 0;
    overflow: hidden;
    border-right: 1px solid var(--border);
  }
  .center {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .right {
    flex: none;
    width: var(--right-w);
    min-width: 0;
    overflow: hidden;
    border-left: 1px solid var(--border);
  }
</style>
