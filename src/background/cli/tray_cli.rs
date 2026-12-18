use seelen_core::system_state::SystrayIconAction;
use slu_ipc::commands::TrayCli;

use crate::error::Result;
use crate::tauri_handlers::Handlers;

/// Process a tray CLI command. Returns a JSON payload string.
pub async fn process(cli: TrayCli) -> Result<Option<String>> {
    use slu_ipc::commands::TrayCommand as T;

    let payload = match cli.command {
        T::ListIcons => serde_json::to_string(&Handlers::list_tray_icons())?,
        T::ListPinned => serde_json::to_string(&Handlers::list_pinned_tray_icons())?,
        T::GetPinState => serde_json::to_string(&Handlers::get_tray_pin_state())?,
        T::Pin { logical_id } => {
            Handlers::pin_tray_icon(logical_id)?;
            serde_json::to_string(&"ok")?
        }
        T::Unpin { logical_id } => {
            Handlers::unpin_tray_icon(logical_id)?;
            serde_json::to_string(&"ok")?
        }
        T::SetOrder { order } => {
            Handlers::set_tray_pin_order(order)?;
            serde_json::to_string(&"ok")?
        }
        T::Send { logical_id, action } => {
            let parsed = parse_action(&action)?;
            Handlers::send_tray_action(logical_id, parsed)?;
            serde_json::to_string(&"ok")?
        }
    };
    Ok(Some(payload))
}

/// Parse a tray action string. Also used by the MCP server surface.
pub fn parse_action(s: &str) -> Result<SystrayIconAction> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "leftclick" => SystrayIconAction::LeftClick,
        "rightclick" => SystrayIconAction::RightClick,
        "middleclick" => SystrayIconAction::MiddleClick,
        "leftdoubleclick" => SystrayIconAction::LeftDoubleClick,
        "hoverenter" => SystrayIconAction::HoverEnter,
        "hoverleave" => SystrayIconAction::HoverLeave,
        "hovermove" => SystrayIconAction::HoverMove,
        other => return Err(format!("Unknown tray action: {other}").into()),
    })
}
