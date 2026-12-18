//! Ordered background startup for the open-source NAI OS host.
//!
//! Starts the NAI-Lattice fabric host after the Tauri shell paints so the
//! observability sink and workstation plane can connect cleanly.

use std::time::{Duration, Instant};

use crate::obs::lattice_host;

/// Let the shell paint and the first widgets settle before starting background services.
const SHELL_SETTLE: Duration = Duration::from_secs(2);
/// The fabric host needs ~10-30 s for ledger + HNSW recovery on a cold boot.
const LATTICE_READY_WAIT: Duration = Duration::from_secs(30);

/// Start the ordered boot sequence once. Safe to call more than once.
pub fn start() {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    STARTED.get_or_init(|| {
        tauri::async_runtime::spawn(async move {
            let started = Instant::now();
            tokio::time::sleep(SHELL_SETTLE).await;

            let phase = Instant::now();
            lattice_host::ensure_on_startup();
            let ready = tokio::task::spawn_blocking(|| {
                lattice_host::wait_until_ready(LATTICE_READY_WAIT)
            })
            .await;
            match ready {
                Ok(Ok(())) => log::info!(
                    "boot: lattice host ready in {} ms",
                    phase.elapsed().as_millis()
                ),
                Ok(Err(err)) => log::warn!(
                    "boot: lattice host not ready after {} ms: {err}",
                    phase.elapsed().as_millis()
                ),
                Err(err) => log::warn!("boot: lattice ready wait task failed: {err}"),
            }

            log::info!(
                "boot: background services sequenced in {} ms",
                started.elapsed().as_millis()
            );
        });
    });
}
