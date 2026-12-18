//! Canonical NAI-Lattice integration (backend side).
//!
//! - `lattice_obs`: the `log::Log` observer that pushes every NAI OS log line
//!   (backend macros, webview consoles, sidecar piped output) into the canonical
//!   `observability.log.v1` stream on the fabric host.
//! - `lattice_host`: lifecycle of the MSIX-bundled fabric host (verify, install
//!   the versioned release, start it, and update it on version change).
//! - `lattice_widgets`: NAI Lattice widget fabric client + native hardware
//!   telemetry fallback for Fancy Toolbar and Settings.

pub mod lattice_host;
pub mod lattice_obs;
pub mod lattice_widgets;