<script lang="ts">
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import MonitorContainers from "./modules/Monitor/infra.svelte";

  $effect(() => {
    void Widget.self.ready().then(() => invoke(SeelenCommand.SetAsWallpaper).catch(() => {}));
  });
</script>

<MonitorContainers />

<style>
  :global(body) {
    width: 100vw;
    height: 100vh;
    overflow: hidden;
    background: #000;
  }

  :global(#root) {
    width: 100%;
    height: 100%;
    overflow: hidden;
  }
</style>
