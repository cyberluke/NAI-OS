//! Production WebView2 DevTools lockdown & `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` scrubber.

#[cfg(not(debug_assertions))]
use std::sync::OnceLock;

use ring::signature::{ED25519, UnparsedPublicKey};

use crate::modules::packages::encrypted_naip::{
    WindowsPlatformSealAnchor, current_unix_sec, decode_hex_64,
};

/// Public Ed25519 release authority key (matches the 32-byte Ed25519 key in `tauri.conf.json` minisign pubkey).
const DEVTOOLS_AUTH_PUBKEY: [u8; 32] = [
    0x97, 0x89, 0x91, 0xd4, 0xf6, 0x82, 0xcd, 0x85, 0xd0, 0x47, 0x69, 0xe7, 0x76, 0xb2, 0x78,
    0xc1, 0xb3, 0xf1, 0xb0, 0xab, 0xbd, 0x02, 0x49, 0x83, 0xce, 0xc7, 0x8e, 0xf9, 0x51, 0x05,
    0xf9, 0x00,
];

/// Verifies an authenticated developer token `<expires_unix_sec>.<ed25519_sig_hex>`
/// bound to `"NAI-DEVTOOLS-AUTH-V1|<device_hw_digest>|<expires_unix_sec>"`.
pub fn verify_devtools_auth_token(
    token: &str,
    device_hw_digest: &str,
    pubkey: &[u8; 32],
    now_unix_sec: i64,
) -> bool {
    let trimmed = token.trim();
    let Some((exp_str, sig_hex)) = trimmed.split_once('.') else {
        return false;
    };
    let Ok(exp_sec) = exp_str.parse::<i64>() else {
        return false;
    };
    if now_unix_sec <= 0 || exp_sec < now_unix_sec {
        return false;
    }
    let Ok(sig_bytes) = decode_hex_64(sig_hex) else {
        return false;
    };
    let message = format!("NAI-DEVTOOLS-AUTH-V1|{device_hw_digest}|{exp_sec}");
    UnparsedPublicKey::new(&ED25519, pubkey)
        .verify(message.as_bytes(), &sig_bytes)
        .is_ok()
}

fn check_release_devtools_token() -> bool {
    use crate::modules::packages::encrypted_naip::HardwareSealAnchor;
    let Ok(token) = std::env::var("NAI_DEVTOOLS_AUTH_TOKEN") else {
        return false;
    };
    if token.trim().is_empty() {
        return false;
    }
    let Ok(hw) = WindowsPlatformSealAnchor.probe_device() else {
        return false;
    };
    // Decode exact 32B Ed25519 public key from minisign base64 line 2 (`RWQG...`, bytes 10..42).
    let pubkey = decode_minisign_ed25519_pubkey()
        .unwrap_or(DEVTOOLS_AUTH_PUBKEY);
    verify_devtools_auth_token(&token, &hw.device_hw_digest, &pubkey, current_unix_sec())
}

fn decode_minisign_ed25519_pubkey() -> Option<[u8; 32]> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD
        .decode("RWQGisOXwvY1iG+XiZHU9oLNhdBHaed2snjBs/Gwq70CSYPOx475UQX5")
        .ok()?;
    if raw.len() != 42 || &raw[0..2] != b"Ed" {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw[10..42]);
    Some(out)
}

/// Returns `true` in debug builds, or in release builds ONLY when a valid,
/// hardware-bound `NAI_DEVTOOLS_AUTH_TOKEN` is present.
pub fn are_devtools_authorized() -> bool {
    #[cfg(debug_assertions)]
    {
        let _ = check_release_devtools_token;
        true
    }
    #[cfg(not(debug_assertions))]
    {
        static AUTHORIZED: OnceLock<bool> = OnceLock::new();
        *AUTHORIZED.get_or_init(check_release_devtools_token)
    }
}

fn is_forbidden_debug_switch_name(lower_flag: &str) -> bool {
    let stripped = lower_flag
        .trim_start_matches('-')
        .trim_start_matches('/');
    matches!(
        stripped,
        "remote-debugging-port"
            | "remote-debugging-pipe"
            | "remote-debugging-address"
            | "remote-allow-origins"
            | "auto-open-devtools-for-tabs"
            | "inspect"
            | "inspect-brk"
    )
}

/// Removes remote-debugging and inspector switches (both `--flag=value` and `--flag value`
/// forms, case-insensitive) from a Chromium / WebView2 browser-arguments string.
pub fn scrub_browser_arguments(raw: &str) -> String {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(tokens.len());
    let mut skip_next_value = false;

    for token in tokens {
        if skip_next_value {
            skip_next_value = false;
            // Consume standalone value token (e.g. `9222` after `--remote-debugging-port`).
            if !token.starts_with('-') && !token.starts_with('/') {
                continue;
            }
        }

        let unquoted = token.trim_matches(['"', '\'']);
        let lower = unquoted.to_ascii_lowercase();
        if let Some((name, _val)) = lower.split_once('=') {
            if is_forbidden_debug_switch_name(name) {
                continue;
            }
        } else if is_forbidden_debug_switch_name(&lower) {
            // Standalone switch like `--remote-debugging-port 9222` may take next token as port/address.
            let bare = lower.trim_start_matches('-').trim_start_matches('/');
            if matches!(
                bare,
                "remote-debugging-port" | "remote-debugging-address" | "remote-allow-origins"
            ) {
                skip_next_value = true;
            }
            continue;
        }

        kept.push(token);
    }

    kept.join(" ")
}

/// Scrubs `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` at process startup in release builds
/// before any WebView2 environment is created.
///
/// # Safety
/// Must be called on the main thread at process startup before worker threads spawn.
#[allow(dead_code)]
pub unsafe fn scrub_webview_environment_variables() {
    if let Ok(existing) = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
        let scrubbed = scrub_browser_arguments(&existing);
        if scrubbed.is_empty() {
            unsafe {
                std::env::remove_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS");
            }
        } else if scrubbed != existing {
            unsafe {
                std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", scrubbed);
            }
        }
    }
}

/// Enforces `ICoreWebView2Settings::SetAreDevToolsEnabled(false)` on a created WebView2 window
/// whenever DevTools are not authorized.
pub fn enforce_webview_inspector_policy(window: &tauri::WebviewWindow) {
    if are_devtools_authorized() {
        return;
    }
    #[cfg(windows)]
    {
        let _ = window.with_webview(|platform_webview| {
            let controller = platform_webview.controller();
            if let Ok(core) = unsafe { controller.CoreWebView2() }
                && let Ok(settings) = unsafe { core.Settings() }
            {
                let _ = unsafe { settings.SetAreDevToolsEnabled(false) };
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::packages::encrypted_naip::hex_lower;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn scrub_browser_arguments_strips_all_remote_debugging_variants() {
        let dirty = "--no-first-run --remote-debugging-port=9222 --disable-gpu --REMOTE-DEBUGGING-PORT 9229 --remote-debugging-pipe /remote-debugging-port=4444 --remote-allow-origins=* --auto-open-devtools-for-tabs --disable-extensions";
        let scrubbed = scrub_browser_arguments(dirty);
        assert_eq!(
            scrubbed,
            "--no-first-run --disable-gpu --disable-extensions"
        );
        assert_eq!(scrub_browser_arguments("--remote-debugging-port=9222"), "");
    }

    #[test]
    fn devtools_auth_token_verifies_valid_signature_and_rejects_expired_or_wrong_hw() {
        let kp = Ed25519KeyPair::from_seed_unchecked(&[0x55u8; 32]).unwrap();
        let mut pub32 = [0u8; 32];
        pub32.copy_from_slice(kp.public_key().as_ref());

        let hw_digest = "ab".repeat(32);
        let now = 1_800_000_000i64;
        let exp = now + 600;
        let msg = format!("NAI-DEVTOOLS-AUTH-V1|{hw_digest}|{exp}");
        let sig_hex = hex_lower(kp.sign(msg.as_bytes()).as_ref());
        let token = format!("{exp}.{sig_hex}");

        assert!(verify_devtools_auth_token(&token, &hw_digest, &pub32, now));
        assert!(!verify_devtools_auth_token(
            &token,
            &hw_digest,
            &pub32,
            exp + 1
        ));
        assert!(!verify_devtools_auth_token(
            &token,
            &"cd".repeat(32),
            &pub32,
            now
        ));
        assert!(!verify_devtools_auth_token("1", &hw_digest, &pub32, now));
    }
}
