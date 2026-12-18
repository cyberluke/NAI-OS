import { relaunch } from "@tauri-apps/plugin-process";
import { terminalBus, TerminalCommand } from "@nai/terminal-bus";

/**
 * Restart NAI OS, ensuring that external dependencies (LUSI and NAI Lattice)
 * are started if they were not already running.
 */
export async function restartNaiOs(): Promise<void> {
  try {
    // Ensure LUSI is started if installed and NAI Lattice host manager is active
    await terminalBus.invoke(TerminalCommand.NaiLusiAutostartEnsure);
  } catch (err) {
    console.warn("Could not ensure background services before restart:", err);
  }

  await relaunch();
}
