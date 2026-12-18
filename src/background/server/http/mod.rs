use std::sync::{LazyLock, RwLock};

use salvo::prelude::*;

use crate::resources::RESOURCES;

static PLAYER_STATE: LazyLock<RwLock<serde_json::Value>> = LazyLock::new(|| {
    RwLock::new(serde_json::json!({
        "active": false,
        "source": "the-player",
        "title": "",
        "kind": "",
        "artist": "",
        "album": "",
        "thumbnail": serde_json::Value::Null,
        "studioMode": "Collector",
        "bpm": serde_json::Value::Null,
        "camelotKey": serde_json::Value::Null,
        "collectorCount": 0,
        "playing": false,
        "positionMs": 0,
        "durationMs": 0,
        "updatedAtMs": 0,
    }))
});

pub fn get_cached_player_state() -> serde_json::Value {
    PLAYER_STATE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

#[handler]
async fn get_player_state(res: &mut Response) {
    res.render(Json(get_cached_player_state()));
}

#[handler]
async fn post_player_state(req: &mut Request, res: &mut Response) {
    let body = match req.payload().await {
        Ok(bytes) => String::from_utf8_lossy(bytes).to_string(),
        Err(_) => String::new(),
    };
    let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(&body) else {
        res.status_code(StatusCode::BAD_REQUEST);
        res.render(Text::Plain("invalid player state json"));
        return;
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if let Some(obj) = payload.as_object_mut() {
        let active = obj.get("active").and_then(serde_json::Value::as_bool).unwrap_or(true);
        let source = obj
            .get("source")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("the-player")
            .to_owned();
        obj.entry("source".to_owned())
            .or_insert_with(|| serde_json::json!(source.clone()));
        obj.entry("owner".to_owned())
            .or_insert_with(|| serde_json::json!(source));
        if active {
            obj.entry("sessionId".to_owned())
                .or_insert_with(|| serde_json::json!("the-player"));
            obj.entry("mediaId".to_owned())
                .or_insert_with(|| serde_json::json!("the-player"));
        } else {
            obj.insert("sessionId".to_owned(), serde_json::Value::Null);
        }
        obj.entry("updatedAtMs".to_owned())
            .or_insert_with(|| serde_json::json!(now_ms));
    }
    if let Ok(mut guard) = PLAYER_STATE.write() {
        *guard = payload.clone();
    }
    let forward_payload = payload.clone();
    crate::app::emit_raw_webview_event("nai::media-session-changed", payload.clone());
    crate::utils::spawn_named_thread("NaiPlayerStateForward", move || {
        let registry = crate::bridge::NaiExtensionRegistry::instance();
        if registry.status().media.installed {
            let _ = registry.call_port_raw(
                crate::bridge::ExtensionPortKind::Media,
                "media_session.sync_player_state",
                forward_payload,
            );
        }
    });
    res.render(Json(serde_json::json!({ "ok": true })));
}

/// Fallback port ("SLU" interpreted as a base-36 number) used when settings
/// were not loaded yet.
pub const LOCAL_API_PORT: u16 = 37_074;

const SCALAR_HTML: &str = include_str!("./scalar.html");

/// Serves the Scalar API reference page. We render this ourselves instead of using
/// `salvo_oapi::scalar::Scalar` so we can load the official Scalar CDN script directly
/// and freely configure it (theme, GitHub link, etc.) in `scalar.html`.
#[handler]
async fn scalar_docs(res: &mut Response) {
    res.render(Text::Html(SCALAR_HTML));
}

#[derive(serde::Serialize, salvo::oapi::ToSchema)]
struct PingResponse {
    name: &'static str,
    version: &'static str,
}

/// Ping
///
/// Returns the name and version of the application.
#[endpoint]
async fn ping() -> Json<PingResponse> {
    Json(PingResponse {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
    })
}

/// Themes
///
/// Returns a list of all available themes.
#[endpoint(tag("Resources"))]
async fn themes() -> Json<Vec<std::sync::Arc<seelen_core::state::Theme>>> {
    Json(RESOURCES.themes())
}

/// Icon Packs
///
/// Returns a list of all available icon packs.
#[endpoint(tag("Resources"))]
async fn icon_packs() -> Json<Vec<std::sync::Arc<seelen_core::state::IconPack>>> {
    Json(RESOURCES.icon_packs())
}

/// Theme Tokens
///
/// Returns the design tokens resolved from all currently enabled themes.
/// Enabled themes are merged in activation order, so themes activated later
/// take priority over the ones activated before them.
#[endpoint(tag("Resources"))]
async fn theme_tokens(
    // Whether to resolve dark-mode tokens. Themes without `tokensDark` fall back to `tokens`.
    dark: salvo::oapi::extract::QueryParam<bool, false>,
) -> Json<seelen_core::state::ThemeTokens> {
    let dark = dark.into_inner().unwrap_or(false);
    let state = crate::state::application::FULL_STATE.load();

    let themes_by_id: std::collections::HashMap<_, _> = RESOURCES
        .themes()
        .into_iter()
        .map(|theme| (theme.id.clone(), theme))
        .collect();

    let tokens = state
        .settings
        .active_themes
        .iter()
        .filter_map(|id| themes_by_id.get(id))
        .filter_map(|theme| {
            if dark {
                theme.tokens_dark.as_ref().or(theme.tokens.as_ref())
            } else {
                theme.tokens.as_ref()
            }
        })
        .cloned()
        .fold(seelen_core::state::ThemeTokens::default(), |acc, tokens| {
            acc.merge(tokens)
        });

    Json(tokens)
}

// ============================ v1 control plane ============================
// Thin JSON adapters over the native WindowCommandCore. Same implementations
// as the GUI webviews, the MCP server and the CLI; no duplicated logic.

fn write_json<T: serde::Serialize + Send + Sync + 'static>(res: &mut Response, value: &T) {
    res.render(Json(value));
}

fn write_action(
    res: &mut Response,
    result: crate::error::Result<seelen_core::system_state::WindowActionResult>,
) {
    match result {
        Ok(action) => res.render(Json(action)),
        Err(err) => {
            res.status_code(StatusCode::BAD_REQUEST);
            res.render(Text::Plain(err.to_string()));
        }
    }
}

/// GET /v1/windows
#[handler]
async fn v1_windows(res: &mut Response) {
    write_json(
        res,
        &crate::modules::weg_core::application::window_entries(),
    );
}

/// GET /v1/apps
#[handler]
async fn v1_apps(res: &mut Response) {
    use std::collections::HashMap;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for e in crate::modules::weg_core::application::window_entries() {
        *counts.entry(e.application).or_default() += 1;
    }
    let apps: Vec<_> = counts
        .into_iter()
        .map(
            |(key, window_count)| seelen_core::system_state::ApplicationEntry { key, window_count },
        )
        .collect();
    write_json(res, &apps);
}

/// GET /v1/windows/{id}
#[handler]
async fn v1_window(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("id").unwrap_or_default();
    match crate::modules::weg_core::application::get_window(&id) {
        Some(entry) => res.render(Json(entry)),
        None => {
            res.status_code(StatusCode::NOT_FOUND);
            res.render(Text::Plain("window not found"));
        }
    }
}

fn id_from(req: &mut Request) -> String {
    req.param::<String>("id").unwrap_or_default()
}

/// POST /v1/windows/{id}/focus
#[handler]
async fn v1_window_focus(req: &mut Request, res: &mut Response) {
    write_action(
        res,
        crate::modules::weg_core::application::focus_window(&id_from(req), "rest"),
    );
}

/// POST /v1/windows/{id}/maximize
#[handler]
async fn v1_window_maximize(req: &mut Request, res: &mut Response) {
    write_action(
        res,
        crate::modules::weg_core::application::maximize_window(&id_from(req), "rest"),
    );
}

/// POST /v1/windows/{id}/restore
#[handler]
async fn v1_window_restore(req: &mut Request, res: &mut Response) {
    write_action(
        res,
        crate::modules::weg_core::application::restore_window(&id_from(req), "rest"),
    );
}

/// POST /v1/windows/{id}/minimize
#[handler]
async fn v1_window_minimize(req: &mut Request, res: &mut Response) {
    write_action(
        res,
        crate::modules::weg_core::application::minimize_window(&id_from(req), "rest"),
    );
}

/// POST /v1/windows/{id}/close
#[handler]
async fn v1_window_close(req: &mut Request, res: &mut Response) {
    write_action(
        res,
        crate::modules::weg_core::application::close_window(&id_from(req), "rest"),
    );
}

/// POST /v1/windows/{id}/focus-maximize (atomic)
#[handler]
async fn v1_window_focus_maximize(req: &mut Request, res: &mut Response) {
    write_action(
        res,
        crate::modules::weg_core::application::focus_and_maximize_window(&id_from(req), "rest"),
    );
}

/// POST /v1/windows/{id}/monitors/{index}
#[handler]
async fn v1_window_monitor(req: &mut Request, res: &mut Response) {
    let index = req.param::<u32>("index").unwrap_or(0);
    write_action(
        res,
        crate::modules::weg_core::application::move_window_to_monitor(&id_from(req), index, "rest"),
    );
}

/// GET /v1/groups/{appId}/order
#[handler]
async fn v1_group_order(req: &mut Request, res: &mut Response) {
    let app = req.param::<String>("appId").unwrap_or_default();
    write_json(
        res,
        &crate::modules::weg_core::application::get_window_order(&app),
    );
}

/// PATCH /v1/groups/{appId}/order  body: ["idA","idB",...]
#[handler]
async fn v1_set_group_order(req: &mut Request, res: &mut Response) {
    let app = req.param::<String>("appId").unwrap_or_default();
    let body = match req.payload().await {
        Ok(bytes) => String::from_utf8_lossy(bytes).to_string(),
        Err(_) => String::new(),
    };
    match serde_json::from_str::<Vec<String>>(&body) {
        Ok(identities) => {
            crate::modules::weg_core::application::set_window_order(&app, &identities);
            res.status_code(StatusCode::NO_CONTENT);
        }
        Err(err) => {
            res.status_code(StatusCode::BAD_REQUEST);
            res.render(Text::Plain(format!("invalid body: {err}")));
        }
    }
}

/// GET /v1/taskbar/items
#[handler]
async fn v1_taskbar_items(res: &mut Response) {
    write_json(
        res,
        &crate::modules::weg_core::application::get_taskbar_order(),
    );
}

/// GET /v1/metrics
#[handler]
async fn v1_metrics(res: &mut Response) {
    write_json(
        res,
        &crate::modules::weg_core::application::automation_metrics(),
    );
}

/// GET /v1/trace
#[handler]
async fn v1_trace(res: &mut Response) {
    write_json(res, &crate::modules::weg_core::application::get_trace());
}

// ============================ v1 system tray ============================
// Same native `system_tray` command core used by the webviews, MCP and CLI.

/// GET /v1/tray/icons
#[handler]
async fn v1_tray_icons(res: &mut Response) {
    write_json(res, &crate::tauri_handlers::Handlers::list_tray_icons());
}

/// GET /v1/tray/pinned
#[handler]
async fn v1_tray_pinned(res: &mut Response) {
    write_json(
        res,
        &crate::tauri_handlers::Handlers::list_pinned_tray_icons(),
    );
}

/// GET /v1/tray/pins
#[handler]
async fn v1_tray_pins(res: &mut Response) {
    write_json(res, &crate::tauri_handlers::Handlers::get_tray_pin_state());
}

fn write_tray_result(res: &mut Response, result: crate::error::Result<()>) {
    match result {
        Ok(()) => {
            res.status_code(StatusCode::NO_CONTENT);
        }
        Err(err) => {
            res.status_code(StatusCode::BAD_REQUEST);
            res.render(Text::Plain(err.to_string()));
        }
    }
}

/// POST /v1/tray/{id}/pin
#[handler]
async fn v1_tray_pin(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("id").unwrap_or_default();
    write_tray_result(res, crate::tauri_handlers::Handlers::pin_tray_icon(id));
}

/// POST /v1/tray/{id}/unpin
#[handler]
async fn v1_tray_unpin(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("id").unwrap_or_default();
    write_tray_result(res, crate::tauri_handlers::Handlers::unpin_tray_icon(id));
}

/// PATCH /v1/tray/order  body: ["keyA","keyB",...]
#[handler]
async fn v1_tray_order(req: &mut Request, res: &mut Response) {
    let body = match req.payload().await {
        Ok(bytes) => String::from_utf8_lossy(bytes).to_string(),
        Err(_) => String::new(),
    };
    match serde_json::from_str::<Vec<String>>(&body) {
        Ok(order) => write_tray_result(
            res,
            crate::tauri_handlers::Handlers::set_tray_pin_order(order),
        ),
        Err(err) => {
            res.status_code(StatusCode::BAD_REQUEST);
            res.render(Text::Plain(format!("invalid body: {err}")));
        }
    }
}

/// POST /v1/tray/{id}/{action}
#[handler]
async fn v1_tray_action(req: &mut Request, res: &mut Response) {
    let id = req.param::<String>("id").unwrap_or_default();
    let action = req.param::<String>("action").unwrap_or_default();
    let parsed = match crate::cli::tray_cli::parse_action(&action) {
        Ok(parsed) => parsed,
        Err(err) => {
            res.status_code(StatusCode::BAD_REQUEST);
            res.render(Text::Plain(err.to_string()));
            return;
        }
    };
    write_tray_result(
        res,
        crate::tauri_handlers::Handlers::send_tray_action(id, parsed),
    );
}

// ============================ mcp json-rpc ============================

/// Minimal stateless MCP (JSON-RPC 2.0) over the same native core.
#[handler]
async fn mcp(req: &mut Request, res: &mut Response) {
    let body = match req.payload().await {
        Ok(bytes) => String::from_utf8_lossy(bytes).to_string(),
        Err(_) => String::new(),
    };
    // `handle_jsonrpc` drives Tauri's async runtime with `block_on` for
    // async-backed tools (agentic catalog/reconcile, N-Pilot, Lattice, …).
    // Calling that on the salvo worker thread panics with "cannot block within
    // a runtime" and closes the connection, so every async tool was silently
    // uncallable over HTTP. Run the dispatcher on a blocking thread instead.
    let answer = match tokio::task::spawn_blocking(move || crate::server::mcp::handle_jsonrpc(&body))
        .await
    {
        Ok(answer) => answer,
        Err(err) => {
            log::error!("mcp dispatcher task failed: {err}");
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32603, "message": "internal error" }
            })
            .to_string()
        }
    };
    res.render(Text::Json(answer));
}

/// Starts the background HTTP server on its own thread, with a dedicated single-threaded
/// runtime, so it never competes with the main runtime workers. Intended to be called once
/// at app startup.
pub fn start_http_server() {
    let spawned = std::thread::Builder::new()
        .name("http-server".into())
        .spawn(|| {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    log::error!("Failed to create HTTP server runtime: {err:?}");
                    return;
                }
            };
            runtime.block_on(run_http_server());
        });

    if let Err(err) = spawned {
        log::error!("Failed to spawn HTTP server thread: {err:?}");
    }
}

fn build_api_router() -> Router {
    Router::new()
        .push(Router::with_path("ping").get(ping))
        .push(
            Router::with_path("nai/player/state")
                .get(get_player_state)
                .post(post_player_state),
        )
        .push(
            Router::with_path("resources")
                .push(Router::with_path("themes").get(themes))
                .push(Router::with_path("themes/tokens").get(theme_tokens))
                .push(Router::with_path("icon-packs").get(icon_packs)),
        )
}

async fn run_http_server() {
    let api = build_api_router();
    let api_prefixed = Router::with_path("api").push(build_api_router());

    let v1 = Router::new()
        .push(
            Router::with_path("windows").get(v1_windows).push(
                Router::with_path("{id}")
                    .get(v1_window)
                    .push(Router::with_path("focus").post(v1_window_focus))
                    .push(Router::with_path("maximize").post(v1_window_maximize))
                    .push(Router::with_path("restore").post(v1_window_restore))
                    .push(Router::with_path("minimize").post(v1_window_minimize))
                    .push(Router::with_path("close").post(v1_window_close))
                    .push(Router::with_path("focus-maximize").post(v1_window_focus_maximize))
                    .push(Router::with_path("monitors/{index}").post(v1_window_monitor)),
            ),
        )
        .push(Router::with_path("apps").get(v1_apps))
        .push(
            Router::with_path("groups/{appId}/order")
                .get(v1_group_order)
                .patch(v1_set_group_order),
        )
        .push(Router::with_path("taskbar/items").get(v1_taskbar_items))
        .push(
            Router::with_path("tray")
                .push(Router::with_path("icons").get(v1_tray_icons))
                .push(Router::with_path("pinned").get(v1_tray_pinned))
                .push(Router::with_path("pins").get(v1_tray_pins))
                .push(Router::with_path("order").patch(v1_tray_order))
                .push(
                    Router::with_path("{id}")
                        .push(Router::with_path("pin").post(v1_tray_pin))
                        .push(Router::with_path("unpin").post(v1_tray_unpin))
                        .push(Router::with_path("{action}").post(v1_tray_action)),
                ),
        )
        .push(Router::with_path("metrics").get(v1_metrics))
        .push(Router::with_path("trace").get(v1_trace));

    let doc = OpenApi::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")).merge_router(&api);

    let automation = {
        let state = crate::state::application::FULL_STATE.load();
        state.settings.by_widget.weg.automation.clone()
    };
    log::info!(
        "automation gate enabled={} rest={} mcp={} port={}",
        automation.enabled,
        automation.rest_enabled,
        automation.mcp_enabled,
        automation.rest_port
    );

    let mut router = Router::new()
        .push(api)
        .push(api_prefixed)
        .push(doc.into_router("/api-doc/openapi.json"))
        .push(Router::with_path("api-doc").goal(scalar_docs));

    if automation.enabled {
        if automation.mcp_enabled {
            router = router.push(Router::with_path("mcp").post(mcp));
        }
        if automation.rest_enabled {
            router = router.push(Router::with_path("v1").push(v1));
        }
    }

    let port = if automation.rest_enabled {
        automation.rest_port
    } else {
        LOCAL_API_PORT
    };

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let acceptor = match TcpListener::new(addr).try_bind().await {
        Ok(acceptor) => acceptor,
        Err(err) => {
            log::error!("Failed to bind HTTP server on {addr}: {err:?}");
            return;
        }
    };

    log::info!("HTTP server listening on {addr}");
    Server::new(acceptor).serve(router).await;
}
