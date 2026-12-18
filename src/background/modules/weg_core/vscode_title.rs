//! Per-user VS Code `window.title` template reader.
//!
//! The identity parser must not assume one title layout: VS Code's
//! `window.title` is user-configurable and differs between stock installs,
//! Insiders and custom builds. Reading it once (cached, mtime-guarded) and
//! extracting `${rootName}` from the actual template is the only reliable
//! generic solution.
//!
//! Efficiency: settings are read at most once per minute per channel; the
//! common path is a mutex lookup + cached regex, never a filesystem read. The
//! user data directory is `%APPDATA%` for both user- and system-wide installers
//! (the installer only changes where the binaries live).

use std::{
    collections::HashMap,
    env, fs,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use regex::Regex;

const CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug)]
struct TitleTemplate {
    regex: Regex,
    root_is_path: bool,
}

struct CacheEntry {
    checked_at: Instant,
    templates: Vec<Arc<TitleTemplate>>,
}

static CACHE: LazyLock<Mutex<HashMap<String, CacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn user_dir(channel: &str) -> Option<PathBuf> {
    let appdata = env::var_os("APPDATA")?;
    let dir = if channel == "vscode-insiders" {
        "Code - Insiders"
    } else {
        "Code"
    };
    Some(PathBuf::from(appdata).join(dir).join("User"))
}

/// Global settings plus every VS Code profile (`User/profiles/<id>/settings.json`).
/// Profile-level `window.title` overrides are common and must be considered;
/// the caller matches each compiled template against the actual title.
fn settings_paths(channel: &str) -> Vec<PathBuf> {
    let Some(user) = user_dir(channel) else {
        return Vec::new();
    };
    let mut paths = vec![user.join("settings.json")];
    if let Ok(entries) = fs::read_dir(user.join("profiles")) {
        let mut profiles: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path().join("settings.json"))
            .filter(|path| path.is_file())
            .collect();
        profiles.sort();
        paths.extend(profiles);
    }
    paths
}

/// Workspace/root name from the actual user template (global or profile), or
/// `None` when no template is available/matches (caller falls back to the
/// heuristic parser).
pub fn workspace(title: &str, channel: &str) -> Option<String> {
    let templates = cached_templates(channel);
    for template in templates.iter() {
        let Some(captures) = template.regex.captures(title) else {
            continue;
        };
        let Some(root) = captures.name("root").map(|value| value.as_str().trim()) else {
            continue;
        };
        if root.is_empty() {
            continue;
        }
        if template.root_is_path {
            let base = root.rsplit(['\\', '/']).next().unwrap_or(root).trim();
            if !base.is_empty() {
                return Some(base.to_string());
            }
            continue;
        }
        return Some(root.to_string());
    }
    None
}

fn cached_templates(channel: &str) -> Vec<Arc<TitleTemplate>> {
    let now = Instant::now();
    let Ok(mut cache) = CACHE.lock() else {
        return Vec::new();
    };
    if let Some(entry) = cache.get(channel) {
        if now.duration_since(entry.checked_at) < CACHE_TTL {
            return entry.templates.clone();
        }
    }
    let mut templates = Vec::new();
    for path in settings_paths(channel) {
        if let Some(template) = read_template(&path) {
            templates.push(Arc::new(template));
        }
    }
    cache.insert(
        channel.to_string(),
        CacheEntry { checked_at: now, templates: templates.clone() },
    );
    templates
}

fn read_template(path: &PathBuf) -> Option<TitleTemplate> {
    let raw = fs::read_to_string(path).ok()?;
    let cleaned = strip_jsonc(&raw);
    let value: serde_json::Value = serde_json::from_str(&cleaned).ok()?;
    let window = value.get("window")?;
    let title = window.get("title")?.as_str()?;
    let separator = window
        .get("titleSeparator")
        .and_then(|value| value.as_str())
        .unwrap_or(" - ");
    compile_template(title, separator)
}

/// Compile a `window.title` template into a matcher with a `root` capture.
/// Variables that denote the active editor/app/profile are non-greedy gaps;
/// any root variable captures the stable workspace name.
fn compile_template(template: &str, separator: &str) -> Option<TitleTemplate> {
    let mut pattern = String::from("^");
    let mut root_kind: Option<bool> = None;
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        pattern.push_str(&regex::escape(&rest[..start]));
        let tail = &rest[start + 2..];
        let end = tail.find('}')?;
        let variable = &tail[..end];
        match variable {
            "separator" => pattern.push_str(&regex::escape(separator)),
            "dirty" => pattern.push_str("(?:●|\\*)?\\s*"),
            "rootName" | "workspaceFolderBasename" | "folderName" => {
                if root_kind.is_none() {
                    pattern.push_str("(?P<root>.+?)");
                    root_kind = Some(false);
                } else {
                    pattern.push_str("(?P<root_extra>.+?)");
                }
            }
            "rootPath" => {
                if root_kind.is_none() {
                    pattern.push_str("(?P<root>.+?)");
                    root_kind = Some(true);
                } else {
                    pattern.push_str("(?P<root_extra>.+?)");
                }
            }
            _ => pattern.push_str(".+?"),
        }
        rest = &tail[end + 1..];
    }
    pattern.push_str(&regex::escape(rest));
    pattern.push('$');
    let root_is_path = root_kind?;
    let regex = Regex::new(&pattern).ok()?;
    Some(TitleTemplate { regex, root_is_path })
}

/// Minimal JSONC sanitizer for VS Code settings: removes // and /* */ comments
/// outside strings and trailing commas before `}` / `]`. VS Code settings are
/// JSONC, so plain serde_json would reject them.
fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(input.len());
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            out.push(byte);
            if escaped {                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            out.push(b'"');
            index += 1;
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() {
            match bytes[index + 1] {
                b'/' => {
                    index += 2;
                    while index < bytes.len() && bytes[index] != b'\n' {
                        index += 1;
                    }
                    continue;
                }
                b'*' => {
                    index += 2;
                    while index + 1 < bytes.len()
                        && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                    {
                        index += 1;
                    }
                    index = (index + 2).min(bytes.len());
                    continue;
                }
                _ => {}
            }
        }
        out.push(byte);
        index += 1;
    }
    let out = String::from_utf8(out).unwrap_or_default();
    let mut cleaned = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        if *ch == ',' {
            let mut lookahead = index + 1;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            if lookahead < chars.len() && matches!(chars[lookahead], '}' | ']') {
                continue;
            }
        }
        cleaned.push(*ch);
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::{compile_template, strip_jsonc};

    fn workspace_of(template: &str, separator: &str, title: &str) -> Option<String> {
        let compiled = compile_template(template, separator)?;
        let captures = compiled.regex.captures(title)?;
        let root = captures.name("root")?.as_str().trim();
        Some(if compiled.root_is_path {
            root.rsplit(['\\', '/']).next().unwrap_or(root).to_string()
        } else {
            root.to_string()
        })
    }

    #[test]
    fn extracts_root_for_editor_first_and_workspace_first_templates() {
        let editor_first = "${activeEditorShort} — ${rootName} — ${profileName}";
        assert_eq!(
            workspace_of(editor_first, " — ", ".onedev-buildspec.yml — Seelen-UI — InsiderV4").as_deref(),
            Some("Seelen-UI")
        );
        let workspace_first = "${rootName} — ${profileName}";
        assert_eq!(
            workspace_of(workspace_first, " — ", "Seelen-UI — InsiderV4").as_deref(),
            Some("Seelen-UI")
        );
        let app_first = "${appName}${separator}${rootName}${separator}${profileName}";
        assert_eq!(
            workspace_of(app_first, " - ", "InsiderV4 - Seelen-UI - default").as_deref(),
            Some("Seelen-UI")
        );
    }

    #[test]
    fn strips_jsonc_comments_and_trailing_commas() {
        let raw = r#"{
          // comment
          "window": {
            "title": "${activeEditorShort} — ${rootName}",
            /* block */
            "titleSeparator": " — ",
          },
        }"#;
        let value: serde_json::Value = serde_json::from_str(&strip_jsonc(raw)).unwrap();
        assert_eq!(value["window"]["titleSeparator"], " — ");
    }
}
