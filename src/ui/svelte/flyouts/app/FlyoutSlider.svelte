<script lang="ts">
  interface Props {
    value: number;
    min: number;
    max: number;
    step?: number;
    orientation: string;
    isDragging?: boolean;
    onValueChange: (value: number) => void;
    onDragChange: (dragging: boolean) => void;
  }

  let {
    value,
    min,
    max,
    step = 1,
    orientation,
    isDragging = false,
    onValueChange,
    onDragChange,
  }: Props = $props();

  let progress = $derived(
    max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0,
  );
</script>

<div
  class="flyout-slider"
  data-orientation={orientation}
  data-dragging={isDragging}
>
  <div class="flyout-slider-fill" style:--progress={progress}></div>
  <input
    type="range"
    data-skin="flat"
    data-orientation={orientation}
    {value}
    onpointerdown={() => onDragChange(true)}
    onpointerup={() => onDragChange(false)}
    onpointercancel={() => onDragChange(false)}
    onblur={() => onDragChange(false)}
    oninput={(e) => onValueChange(Number(e.currentTarget.value))}
    {min}
    {max}
    {step}
  />
</div>

<style>
  .flyout-slider {
    position: relative;
    flex: 1;
    min-width: 0;
    height: 1.5rem;
    border-radius: 8px;
    overflow: hidden;
    background: oklch(from var(--slu-std-ui-hover-color) l c h / 0.2);
  }

  .flyout-slider[data-orientation="vertical"] {
    width: 1.5rem;
    height: 100%;
    min-height: 0;
  }

  .flyout-slider-fill {
    position: absolute;
    inset: 0;
    pointer-events: none;
    background-color: var(--slu-std-ui-color);
    transform-origin: left center;
    transform: scaleX(var(--progress, 0));
    transition: transform 90ms cubic-bezier(0.22, 1, 0.36, 1);
    will-change: transform;
  }

  .flyout-slider[data-orientation="vertical"] .flyout-slider-fill {
    transform-origin: center bottom;
    transform: scaleY(var(--progress, 0));
  }

  .flyout-slider[data-dragging="true"] .flyout-slider-fill {
    transition: none;
  }

  .flyout-slider :global(input[type="range"][data-skin="flat"]) {
    position: relative;
    z-index: 1;
    width: 100%;
    height: 100%;
    margin: 0;
    background: transparent;
    border-radius: 0;
  }

  .flyout-slider :global(input[type="range"][data-skin="flat"]::-webkit-slider-thumb) {
    box-shadow: none;
  }

  @media (prefers-reduced-motion: reduce) {
    .flyout-slider-fill {
      transition: none;
      will-change: auto;
    }
  }
</style>
