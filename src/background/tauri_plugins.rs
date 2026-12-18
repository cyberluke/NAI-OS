use tauri::{Builder, Wry};

pub fn register_plugins(app_builder: Builder<Wry>) -> Builder<Wry> {
    // tauri_plugin_deep_link is intentionally omitted: the nai-os URI scheme
    // is declared in tauri.conf.json only for the bundler to
    // inject them into installer.nsi; no runtime URL callback handling is
    // needed because protocol activation arrives as a CLI argument and is
    // forwarded to the running instance via IPC (see cli::uri::process_uri).
    // Running both activation paths in parallel would duplicate downloads.
    app_builder
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
}
