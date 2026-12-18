/**
 * Drag-hover switch state for the dock.
 *
 * While the user drags something with the left button pressed (e.g. files
 * from the Explorer) over the dock, hovering an app item switches to that app
 * so the drag can be finished inside the target window — even when the preview
 * trigger setting is "Click" (hover behaviour disabled). The pressed button is
 * the drag signal; the switch fires only when the hovered item changes, so
 * moving across the dock seamlessly switches between apps without repeats.
 */

interface DragHoverTarget {
  el: HTMLElement;
  activate: () => void;
  drop?: (paths: string[]) => boolean | Promise<boolean>;
}

const targets: DragHoverTarget[] = [];
let active: DragHoverTarget | null = null;

/**
 * Register a dock item as a drag-hover switch target.
 * `drop` handles files released directly on the item (app focus + open with
 * that app); returning false falls back to pinning the file.
 * Returns an unregister function (call it when the item is destroyed).
 */
export function registerDragHoverTarget(
  el: HTMLElement,
  activate: () => void,
  drop?: (paths: string[]) => boolean | Promise<boolean>,
): () => void {
  const target: DragHoverTarget = { el, activate, drop };
  targets.push(target);
  return () => {
    const index = targets.indexOf(target);
    if (index >= 0) {
      targets.splice(index, 1);
    }
    if (active === target) {
      active = null;
    }
  };
}

/** Deliver files dropped directly on a registered item. Returns true when handled. */
export async function dropOnDragTarget(el: HTMLElement, paths: string[]): Promise<boolean> {
  const target = targets.find((candidate) => candidate.el === el);
  if (!target?.drop) return false;
  return await target.drop(paths);
}

/**
 * Claim `el` as the drag-hovered item. The activation (app switch) fires only
 * when the hovered item changes; repeated claims for the same item are no-ops.
 * Claiming an element that is not a registered target releases the previous
 * claim without switching.
 */
export function claimDragHover(el: HTMLElement): void {
  if (active?.el === el) {
    return;
  }
  active = targets.find((t) => t.el === el) ?? null;
  active?.activate();
}

/** Release the drag-hover claim for `el` (or for any item when omitted). */
export function clearDragHover(el?: HTMLElement): void {
  if (!el || active?.el === el) {
    active = null;
  }
}

/**
 * Resolve the dock item under a client-space point.
 * Used by the native drag-drop listener, which reports physical window
 * positions that must be converted to CSS px before calling this.
 */
export function resolveDragHoverTarget(clientX: number, clientY: number): HTMLElement | null {
  return (
    document
      .elementFromPoint(clientX, clientY)
      ?.closest<HTMLElement>("[data-weg-item]") ?? null
  );
}
