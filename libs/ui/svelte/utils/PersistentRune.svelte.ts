import type { ZodSchema } from "zod";
import { invoke, SeelenCommand } from "@seelen-ui/lib";
import { debounce } from "lodash";

export class PersistentRune<T> {
  private _ready = false;
  private _hasStoredValue = false;
  private _value: T;
  private storeKey: string;
  private schema?: ZodSchema<T>;
  private debouncedSave: ReturnType<typeof debounce>;
  /** Resolves once the non-blocking background hydration has settled, so a
   *  seeding/introspection step can safely read `hasStoredValue`/`value`
   *  without racing the mount-critical path. */
  private _hydrated: Promise<void> = Promise.resolve();

  private constructor(storeKey: string, initial: T, schema?: ZodSchema<T>) {
    this.storeKey = storeKey;
    this.schema = schema;
    this._value = $state(initial);
    this.debouncedSave = debounce(this.saveToFile.bind(this), 500);
  }

  static async create<T>(
    storeKey: string,
    initial: T,
    schema?: ZodSchema<T>,
  ): Promise<PersistentRune<T>> {
    const rune = new PersistentRune(storeKey, initial, schema);
    const stored = await rune.loadFromFile();
    if (stored !== null) {
      rune._value = stored; // _ready=false → no save triggered
      rune._hasStoredValue = true;
    }
    rune._ready = true;
    return rune;
  }

  /**
   * Non-blocking factory for the widget-mount critical path.
   *
   * `create()` awaits a `ReadFile` IPC round-trip to the backend; a widget that
   * `await`s it at module scope cannot reach `Ready` (and therefore fails the
   * liveness watchdog) while that IPC stalls under load — "widget stopped
   * responding too many times". This variant constructs the rune synchronously
   * with the initial value (so first paint is immediate) and hydrates the stored
   * value in the background. `value` keeps `initial` until the load finishes;
   * the save path (`_ready`) only becomes active after hydration completes.
   *
   * NOTE: because it returns immediately, `_ready` is set inside the background
   * `loadFromFile()` continuation, so an early user mutation before hydration
   * still wins (the load result is discarded for an already-hydrated rune).
   */
  static createNonBlocking<T>(
    storeKey: string,
    initial: T,
    schema?: ZodSchema<T>,
  ): PersistentRune<T> {
    const rune = new PersistentRune(storeKey, initial, schema);
    rune._hydrated = rune.loadFromFile().then((stored) => {
      if (stored !== null && !rune._hasStoredValue) {
        rune._value = stored; // _ready stays false → no save triggered
        rune._hasStoredValue = true;
      }
      rune._ready = true;
    });
    return rune;
  }

  /** Await this before reading `hasStoredValue`/`value` when a write (e.g.
   *  seeding) must not race the background hydration. Resolves as soon as the
   *  load-from-file settles (or immediately for blocking `create()`). */
  get hydrated(): Promise<void> {
    return this._hydrated;
  }

  private async loadFromFile(): Promise<T | null> {
    try {
      const content = await invoke(SeelenCommand.ReadFile, {
        filename: `${this.storeKey}.json`,
      });

      const parsed = JSON.parse(content);
      if (this.schema) {
        return this.schema.parse(parsed);
      }

      return parsed as T;
    } catch {
      // File doesn't exist or is invalid, ignore
      return null;
    }
  }

  private async saveToFile(value: T): Promise<void> {
    try {
      await invoke(SeelenCommand.WriteFile, {
        filename: `${this.storeKey}.json`,
        content: JSON.stringify(value),
      });
    } catch (error) {
      console.error(`Failed to save to file (key: ${this.storeKey}):`, error);
    }
  }

  get value(): T {
    return this._value;
  }

  set value(value: T) {
    this._value = value;
    if (this._ready) {
      this.debouncedSave(value);
    }
  }

  /** Distinguishes an explicitly saved empty collection from a new profile. */
  get hasStoredValue(): boolean {
    return this._hasStoredValue;
  }
}

/**
 * Helper function to create a PersistentRune
 *
 * @example
 * const count = await persistentRune('counter', 0);
 * count.value++; // Automatically saved to file
 *
 * @example with zod validation
 * import { z } from 'zod';
 * const schema = z.number();
 * const count = await persistentRune('counter', 0, schema);
 * count.value++; // Validated and saved to file
 */
export function persistentRune<T>(
  storeKey: string,
  initial: T,
  schema?: ZodSchema<T>,
): Promise<PersistentRune<T>> {
  return PersistentRune.create(storeKey, initial, schema);
}

/**
 * Non-blocking variant of `persistentRune` for module/mount-critical paths: it
 * returns the rune immediately (never awaits the `ReadFile` IPC) so a widget
 * can render first paint and pass its liveness probe while stored state
 * hydrates in the background. See `PersistentRune.createNonBlocking`.
 */
export function persistentRuneIdle<T>(
  storeKey: string,
  initial: T,
  schema?: ZodSchema<T>,
): PersistentRune<T> {
  return PersistentRune.createNonBlocking(storeKey, initial, schema);
}
