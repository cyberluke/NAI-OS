// UX improvements that do not belong to a specific widget.
// Tooltips are handled by the canonical controller in `libs/ui/tooltip`
// (attached from `index.ts`); keep this file for the remaining UX helpers.

// UX for sliders

document.addEventListener(
  "wheel",
  (e: WheelEvent) => {
    const target = e.target;
    if (
      !target ||
      !(target instanceof HTMLInputElement) ||
      target.type !== "range" ||
      !target.dataset.skin
    ) {
      return;
    }

    if (target.disabled) {
      return;
    }

    e.preventDefault();

    const step = Number(target.step) || 1;
    const min = target.min !== "" ? Number(target.min) : 0;
    const max = target.max !== "" ? Number(target.max) : 100;
    const direction = e.deltaY < 0 ? 1 : -1;

    const value = Math.max(min, Math.min(max, Number(target.value) + direction * step));
    if (value === Number(target.value)) {
      return;
    }

    target.value = String(value);
    target.dispatchEvent(new Event("input", { bubbles: true }));
    target.dispatchEvent(new Event("change", { bubbles: true }));
  },
  { passive: false, capture: true },
);
