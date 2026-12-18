use windows::Win32::Foundation::HWND;

use crate::error::Result;

use super::SeelenWall;

impl crate::tauri_handlers::Handlers {
    pub fn set_as_wallpaper(webview: tauri::WebviewWindow) -> Result<()> {
        let hwnd = HWND(webview.hwnd()?.0);
        SeelenWall::attach_or_retry_wallpaper(hwnd)
    }
}
