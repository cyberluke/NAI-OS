use std::sync::LazyLock;

#[cfg(dev)]
use owo_colors::OwoColorize;

use windows::Win32::UI::Shell::FOLDERID_LocalAppData;

use crate::{error::Result, windows_api::WindowsApi};

pub struct SeelenLogger {}

fn format_now() -> String {
    static FMT: LazyLock<Vec<time::format_description::BorrowedFormatItem>> = LazyLock::new(|| {
        time::format_description::parse_borrowed::<1>(
            "[[[year]-[month]-[day]][[[hour]:[minute]:[second]]",
        )
        .expect("valid time format")
    });

    time::OffsetDateTime::now_local()
        .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
        .format(&FMT)
        .unwrap_or_else(|_| "?time?".to_owned())
}

impl SeelenLogger {
    const MAX_LOG_SIZE: u64 = 5 * 1024 * 1024; // 5MB

    pub fn init() -> Result<()> {
        let logs_folder =
            WindowsApi::known_folder(FOLDERID_LocalAppData)?.join("com.naios.nai-os/logs");
        std::fs::create_dir_all(&logs_folder)?;

        let log_path = logs_folder.join("NAI OS.log");
        if log_path.exists() {
            let metadata = std::fs::metadata(&log_path)?;
            if metadata.len() > Self::MAX_LOG_SIZE {
                let bak_path = logs_folder.join("NAI OS.log.bak");
                std::fs::rename(&log_path, &bak_path)?;
            }
        }

        let file_dispatch = fern::Dispatch::new()
            .format(|out, message, record| {
                out.finish(format_args!(
                    "{}[{}][{}] {}",
                    format_now(),
                    record.level(),
                    record.target(),
                    message
                ))
            })
            .chain(fern::log_file(log_path)?);

        let dispatch = fern::Dispatch::new()
            .level(log::LevelFilter::Trace)
            .level_for("tao", log::LevelFilter::Error)
            .level_for("os_info", log::LevelFilter::Error)
            .level_for("notify", log::LevelFilter::Error)
            .level_for("notify_debouncer_full", log::LevelFilter::Error)
            .level_for("discord_presence", log::LevelFilter::Error)
            .level_for("wmi", log::LevelFilter::Error)
            .chain(file_dispatch);

        #[cfg(dev)]
        let dispatch = dispatch.chain(
            fern::Dispatch::new()
                .format(|out, message, record| {
                    out.finish(format_args!(
                        "{}[{}][{}] {}",
                        format_now(),
                        match record.level() {
                            log::Level::Error => "ERROR".red().to_string(),
                            log::Level::Warn => "WARN~".yellow().to_string(),
                            log::Level::Info => "INFO~".bright_blue().to_string(),
                            log::Level::Debug => "DEBUG".bright_green().to_string(),
                            log::Level::Trace => "TRACE".bright_black().to_string(),
                        },
                        if record.level() == log::Level::Error {
                            record
                                .file()
                                .filter(|f| !f.contains("exposed.rs"))
                                .map(|f| {
                                    format!(
                                        "{}:{}",
                                        f.replace("\\", "/"),
                                        record.line().unwrap_or_default()
                                    )
                                })
                                .unwrap_or_else(|| record.target().to_owned())
                                .bright_red()
                                .to_string()
                        } else {
                            record.target().bright_black().to_string()
                        },
                        message
                    ))
                })
                .chain(std::io::stdout()),
        );

        // Install ONE process-wide logger: the fern dispatch (file + stdout) PLUS
        // Install ONE process-wide logger: the fern dispatch (file + stdout)
        // PLUS the NAI-Lattice observer. `dispatch.into_log()` consumes the built
        // dispatch and returns its `log::Log` + max level (fern 0.7; there is no
        // `.handle()`), which we route through `SeelenMultiLog` via
        // `set_boxed_logger` — this keeps all current file/console output AND
        // ingests every line into the canonical `observability.log.v1` stream
        // (all layers: backend macros, webview consoles via log_from_webview,
        // sidecar piped output).
        let (max_level, fern_log) = dispatch.into_log();
        log::set_boxed_logger(Box::new(SeelenMultiLog { fern: fern_log }))
            .map_err(|e| std::io::Error::other(format!("log set_boxed_logger: {e}")))?;
        log::set_max_level(max_level);
        // Start the NAI-Lattice fabric observer connection at boot (not lazily on
        // the first INFO record), so a quiet boot still reaches the ledger and
        // every fix/issue leaves an observable trace.
        crate::obs::lattice_obs::ensure_connected();
        register_panic_hook();
        Ok(())
    }
}

/// Composed `log::Log` used as the process-wide logger: the existing fern
/// dispatch (file + stdout) PLUS the NAI-Lattice observer, so every backend /
/// webview-console / sidecar log line is ALSO ingested into the canonical
/// `observability.log.v1` stream. Installed by `SeelenLogger::init`.
pub struct SeelenMultiLog {
    pub fern: Box<dyn log::Log + Send + Sync>,
}

impl log::Log for SeelenMultiLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.fern.enabled(metadata)
    }
    fn log(&self, record: &log::Record) {
        self.fern.log(record);
        crate::obs::lattice_obs::LatticeLogObserver::new().log(record);
    }
    fn flush(&self) {
        self.fern.flush();
        crate::obs::lattice_obs::LatticeLogObserver::new().flush();
    }
}

pub fn register_panic_hook() {
    let base_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let cause = info
            .payload()
            .downcast_ref::<String>()
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                info.payload()
                    .downcast_ref::<&str>()
                    .unwrap_or(&"<cause unknown>")
                    .to_string()
            });

        let mut string_location = String::from("<location unknown>");
        if let Some(location) = info.location() {
            string_location = format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            );
        }

        log::error!("A panic occurred:\n  Cause: {cause}\n  Location: {string_location}");
        base_hook(info);
    }));
}
