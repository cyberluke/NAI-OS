<script lang="ts">
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import { Icon } from "libs/ui/svelte/components/Icon";
  import { brightnessIcon } from "libs/ui/utils";
  import { throttle } from "lodash";
  import type { MonitorBrightness } from "@seelen-ui/lib/types";
  import FlyoutSlider from "./FlyoutSlider.svelte";

  interface Props {
    brightness: MonitorBrightness;
    orientation: string;
  }

  let { brightness, orientation }: Props = $props();

  // svelte-ignore state_referenced_locally
  let currentBrightness = $state(brightness.currentBrightness);
  let isDragging = $state(false);
  let minBrightness = $derived(brightness.availableLevels[0] ?? 0);
  let maxBrightness = $derived(
    brightness.availableLevels[brightness.levels] ??
      brightness.availableLevels[brightness.availableLevels.length - 1] ??
      100,
  );

  $effect(() => {
    if (!isDragging) currentBrightness = brightness.currentBrightness;
  });

  const setBrightnessThrottled = throttle((instanceName: string, level: number) => {
    invoke(SeelenCommand.SetMonitorBrightness, { instanceName, level });
  }, 100);
</script>

<div class="brightness">
  <Icon iconName={brightnessIcon(currentBrightness)} />
  <FlyoutSlider
    value={currentBrightness}
    min={minBrightness}
    max={maxBrightness}
    {orientation}
    {isDragging}
    onDragChange={(dragging) => (isDragging = dragging)}
    onValueChange={(val) => {
      currentBrightness = val;
      setBrightnessThrottled(brightness.instanceName, val);
    }}
  />
  <span class="flyout-value-label">{Math.round(currentBrightness)}%</span>
</div>
