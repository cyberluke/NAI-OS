//! NAI Lattice widget fabric client + native fallback.
//!
//! The fabric host owns widget descriptors and typed values. NAI OS owns the
//! toolbar composition and rendering; this module is the thin desktop client:
//!
//! * one multiplexed snapshot request per toolbar poll (all visible widgets);
//! * a short-lived last-good cache so a slow host tick does not blank the bar;
//! * a native hardware fallback when the host is not installed/running, so the
//!   toolbar still shows CPU/RAM/GPU memory instead of inventing values.
//!
//! The fallback never claims inference/SIGNAL data. Those widgets are returned
//! as `unavailable` with the real reason.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::Client;
use serde_json::{Value, json};

const SNAPSHOT_TIMEOUT_MS: u64 = 900;
const CATALOG_TIMEOUT_MS: u64 = 1_200;
const LAST_GOOD_TTL_MS: u64 = 15_000;
const FALLBACK_SAMPLE_TTL_MS: u64 = 2_000;
const CATALOG_CACHE_TTL_MS: u64 = 15_000;
const MAX_WIDGETS: usize = 64;
const DEFAULT_CONTROL_PORT: u16 = 8787;
const BLOCKING_WAIT_TIMEOUT: Duration = Duration::from_secs(5);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn http() -> &'static Client {
    static HTTP: LazyLock<Client> = LazyLock::new(|| {
        Client::builder()
            .connect_timeout(Duration::from_millis(350))
            .timeout(Duration::from_millis(SNAPSHOT_TIMEOUT_MS))
            // Loopback only: a corporate/system proxy must never intercept the
            // local fabric host.
            .no_proxy()
            .build()
            .unwrap_or_default()
    });
    &HTTP
}

fn widget_tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("nai-lattice-widgets")
            .build()
            .expect("nai-lattice-widgets tokio runtime")
    })
}

/// Read the fabric host's control HTTP port from
/// `%LOCALAPPDATA%\NAI\Lattice\v1\endpoint.json` (`control_http_port`),
/// falling back to `8787` when either `endpoint.json` or `active.json` is
/// present on disk.
fn endpoint_host_control_port_in(lattice_dir: &Path) -> Option<u16> {
    let endpoint_path = lattice_dir.join("v1").join("endpoint.json");
    if endpoint_path.is_file() {
        if let Ok(text) = std::fs::read_to_string(&endpoint_path) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                if let Some(port) = parsed
                    .get("control_http_port")
                    .and_then(Value::as_u64)
                    .and_then(|p| u16::try_from(p).ok())
                    .filter(|p| *p > 0)
                {
                    return Some(port);
                }
            }
        }
        return Some(DEFAULT_CONTROL_PORT);
    }
    if lattice_dir.join("active.json").is_file() {
        return Some(DEFAULT_CONTROL_PORT);
    }
    None
}

pub fn endpoint_host_control_port() -> Option<u16> {
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)?;
    endpoint_host_control_port_in(&local.join("NAI").join("Lattice"))
}

/// Clean and bound the widget ids a webview asks for. Unknown/duplicate ids are
/// dropped and the request is capped before it reaches the host.
fn sanitize_ids(ids: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || id.len() > 120 {
            continue;
        }
        if !id.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '_'
        }) {
            continue;
        }
        if seen.insert(id.to_string()) {
            out.push(id.to_string());
        }
        if out.len() >= MAX_WIDGETS {
            break;
        }
    }
    out
}

fn lattice_meta(port: Option<u16>, available: bool, stale: bool, error: Option<&str>) -> Value {
    json!({
        "available": available,
        "stale": stale,
        "controlPort": port,
        "dashboardUrl": port.map(|port| format!("http://127.0.0.1:{port}/lattice")),
        "widgetsUrl": port.map(|port| format!("http://127.0.0.1:{port}/lattice/api/widgets")),
        "iconUrl": port.map(|port| format!("http://127.0.0.1:{port}/lattice/icon")),
        "error": error,
    })
}

fn unavailable_value(source: &str, detail: &str) -> Value {
    json!({
        "state": "unavailable",
        "sampledAt": now_ms(),
        "source": source,
        "label": "—",
        "value": null,
        "detail": detail,
        "channels": {},
        "messages": [],
    })
}

fn native_value(
    sampled_at: u64,
    source: &str,
    label: String,
    value: Value,
    unit: Option<&str>,
    detail: String,
    channels: Value,
) -> Value {
    json!({
        "state": "measured",
        "sampledAt": sampled_at,
        "source": source,
        "label": label,
        "value": value,
        "unit": unit,
        "detail": detail,
        "channels": channels,
        "messages": [],
    })
}

/// Dashboard panel targeted by a widget CTA. The Lattice dashboard supports
/// `?panel=<module>`; unknown ids are ignored by its own validator.
fn panel_target_for_widget(id: &str) -> &'static str {
    match id {
        "hardware.cpu"
        | "hardware.memory"
        | "hardware.gpu.dedicated"
        | "hardware.gpu.integrated"
        | "hardware.npu" => "/lattice?panel=host",
        "inference.lusi" | "inference.cyberlukes-beehive" => "/lattice?panel=execution-chain",
        "signal.newswire" => "/lattice?panel=markets-news",
        "lattice.summary" => "/lattice?panel=health",
        "lattice.activity" => "/lattice?panel=log-tail",
        _ => "/lattice",
    }
}

fn descriptor(
    id: &str,
    title: &str,
    description: &str,
    category: &str,
    presentation: &[&str],
    channels: &[&str],
    primary: &str,
    min_width: u32,
    preferred_width: u32,
    priority: u32,
    available: bool,
    unavailable_reason: Option<&str>,
) -> Value {
    json!({
        "schema": "nai.widget.v1",
        "id": id,
        "provider": if available { "nai.os.telemetry" } else { "nai.lattice" },
        "title": title,
        "description": description,
        "category": category,
        "presentation": presentation,
        "channels": channels,
        "primaryChannel": primary,
        "sizing": {
            "minWidth": min_width,
            "preferredWidth": preferred_width,
            "priority": priority,
            "collapsible": true,
        },
        "actions": [{
            "id": "open",
            "label": "Open NAI Lattice",
            "kind": "open-dashboard",
            "target": panel_target_for_widget(id),
        }],
        "source": if available { "native" } else { "lattice" },
        "available": available,
        "unavailableReason": unavailable_reason,
        "value": unavailable_value(
            if available { "nai.os.telemetry" } else { "nai.lattice" },
            unavailable_reason.unwrap_or("the provider has not produced a value yet"),
        ),
    })
}

fn native_hardware_descriptors() -> Vec<Value> {
    vec![
        descriptor(
            "hardware.cpu",
            "CPU",
            "Mean logical-processor busy percentage (NAI OS native sampler).",
            "hardware",
            &["metric", "sparkline"],
            &["hardware.cpu.utilization"],
            "hardware.cpu.utilization",
            46,
            64,
            90,
            true,
            None,
        ),
        descriptor(
            "hardware.memory",
            "RAM",
            "Physical memory in use (NAI OS native sampler).",
            "hardware",
            &["metric", "sparkline"],
            &[
                "hardware.memory.used_bytes",
                "hardware.memory.total_bytes",
                "hardware.memory.percent",
            ],
            "hardware.memory.percent",
            56,
            84,
            85,
            true,
            None,
        ),
        descriptor(
            "hardware.gpu.dedicated",
            "dGPU",
            "Dedicated GPU memory from DXGI (native fallback has no utilization counter).",
            "hardware",
            &["metric"],
            &[
                "hardware.gpu.dedicated.memory_used_bytes",
                "hardware.gpu.dedicated.memory_total_bytes",
                "hardware.gpu.dedicated.memory_percent",
            ],
            "hardware.gpu.dedicated.memory_percent",
            56,
            88,
            80,
            true,
            None,
        ),
        descriptor(
            "hardware.gpu.integrated",
            "iGPU",
            "Integrated GPU shared-memory pressure from DXGI (native fallback).",
            "hardware",
            &["metric"],
            &[
                "hardware.gpu.integrated.memory_used_bytes",
                "hardware.gpu.integrated.memory_percent",
            ],
            "hardware.gpu.integrated.memory_percent",
            56,
            88,
            60,
            true,
            None,
        ),
        descriptor(
            "hardware.npu",
            "NPU",
            "NPU presence from PnP (native fallback has no utilization counter).",
            "hardware",
            &["status"],
            &["hardware.npu.status"],
            "hardware.npu.status",
            52,
            72,
            70,
            true,
            None,
        ),
    ]
}

/// Lattice-owned module/widget specs are served by the fabric host
/// (`/lattice/api/widgets` and `/lattice/api/modules`). NAI OS is a renderer:
/// it must not redeclare Lattice ids, channels, titles or ticker definitions.
/// When the host is down the toolbar keeps native hardware only; the Lattice
/// status itself is reported as unavailable.
fn lattice_owned_descriptors() -> Vec<Value> {
    Vec::new()
}

fn cpu_sample(sys: &mut sysinfo::System) -> Value {
    sys.refresh_cpu_all();
    let cores = sys.cpus();
    let count = cores.len().max(1);
    let usage: f32 = cores.iter().map(|c| c.cpu_usage()).sum::<f32>() / count as f32;
    let frequency: u64 = cores.iter().map(|c| c.frequency()).sum::<u64>() / count as u64;
    json!({
        "usagePercent": usage as f64,
        "frequencyMHz": frequency,
        "cores": count,
        "definition": "mean per-core busy percentage",
        "source": "sysinfo",
    })
}

fn memory_sample(sys: &mut sysinfo::System) -> Value {
    sys.refresh_memory();
    json!({
        "usedBytes": sys.used_memory(),
        "totalBytes": sys.total_memory(),
        "freeBytes": sys.free_memory(),
        "definition": "physical working set (used = total - free)",
        "source": "sysinfo",
    })
}

#[cfg(target_os = "windows")]
fn trim_wide(raw: &[u16]) -> String {
    let end = raw.iter().position(|c| *c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

#[cfg(target_os = "windows")]
fn memory_info(
    adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter1,
    group: windows::Win32::Graphics::Dxgi::DXGI_MEMORY_SEGMENT_GROUP,
) -> Value {
    use windows::Win32::Graphics::Dxgi::{DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3};
    use windows_core::Interface;

    let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() else {
        return json!({ "state": "unavailable" });
    };
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    if unsafe { adapter3.QueryVideoMemoryInfo(0, group, &mut info) }.is_err() {
        return json!({ "state": "unavailable" });
    }
    json!({
        "usedBytes": info.CurrentUsage,
        "budgetBytes": info.Budget,
        "reservationBytes": info.CurrentReservation,
        "state": "measured",
        "note": "WDDM budget (estimated occupancy, not a hard total)",
    })
}

#[cfg(target_os = "windows")]
fn adapter_samples() -> Vec<Value> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
        DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, IDXGIFactory1,
    };

    let mut adapters = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return adapters;
    };

    let mut index = 0u32;
    loop {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        index += 1;

        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let desc: DXGI_ADAPTER_DESC1 = desc;

        adapters.push(json!({
            "index": index - 1,
            "name": trim_wide(&desc.Description),
            "luid": format!("{}:{}", desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart),
            "pci": {
                "vendorId": format!("0x{:04X}", desc.VendorId),
                "deviceId": format!("0x{:04X}", desc.DeviceId),
                "subSystemId": format!("0x{:08X}", desc.SubSysId),
            },
            "dedicatedTotalBytes": desc.DedicatedVideoMemory as u64,
            "dedicated": memory_info(&adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL),
            "shared": memory_info(&adapter, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL),
            "source": "dxgi",
        }));
    }
    adapters
}

#[cfg(not(target_os = "windows"))]
fn adapter_samples() -> Vec<Value> {
    Vec::new()
}

#[cfg(target_os = "windows")]
#[derive(serde::Deserialize)]
struct NpuEntity {
    #[serde(rename = "Name")]
    name: Option<String>,
}

#[cfg(target_os = "windows")]
fn npu_sample() -> Value {
    let connection = match wmi::WMIConnection::new() {
        Ok(connection) => connection,
        Err(error) => return json!({ "state": "unavailable", "note": error.to_string() }),
    };

    let rows: Vec<NpuEntity> =
        match connection.raw_query("SELECT Name FROM Win32_PnPEntity WHERE Name IS NOT NULL") {
            Ok(rows) => rows,
            Err(error) => return json!({ "state": "unavailable", "note": error.to_string() }),
        };

    let npu = rows.into_iter().filter_map(|row| row.name).find(|name| {
        let lower = name.to_lowercase();
        lower.contains("npu") || lower.contains("neural processing")
    });

    match npu {
        Some(name) => json!({
            "state": "present",
            "name": name,
            "activity": "estimated",
            "source": "wmi:Win32_PnPEntity",
        }),
        None => json!({
            "state": "unavailable",
            "name": "NPU: unavailable/unsupported",
            "source": "wmi:Win32_PnPEntity",
        }),
    }
}

#[cfg(not(target_os = "windows"))]
fn npu_sample() -> Value {
    json!({ "state": "unavailable" })
}

fn sample_native_telemetry() -> Value {
    let mut sys = sysinfo::System::new();
    sys.refresh_cpu_all();
    std::thread::sleep(Duration::from_millis(10));

    json!({
        "schema": "nai.telemetry/v1",
        "sampledAtMs": now_ms(),
        "cpu": cpu_sample(&mut sys),
        "memory": memory_sample(&mut sys),
        "adapters": adapter_samples(),
        "npu": npu_sample(),
    })
}

fn telemetry_sample_cached() -> Value {
    static CACHE: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, value)) = guard.as_ref() {
            if at.elapsed() < Duration::from_millis(FALLBACK_SAMPLE_TTL_MS) {
                return value.clone();
            }
        }
    }
    let value = sample_native_telemetry();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), value.clone()));
    }
    value
}

fn as_f64(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| value.is_finite())
}

fn bytes_gib(bytes: f64) -> String {
    let gib = bytes / 1_073_741_824.0;
    if gib >= 100.0 {
        format!("{gib:.0}G")
    } else if gib >= 10.0 {
        format!("{gib:.1}G")
    } else {
        format!("{gib:.2}G")
    }
}

fn native_cpu_value(telemetry: &Value) -> Value {
    let sampled_at = telemetry
        .get("sampledAtMs")
        .and_then(Value::as_u64)
        .unwrap_or_else(now_ms);
    let cpu = &telemetry["cpu"];
    let usage = as_f64(&cpu["usagePercent"]);
    let cores = cpu.get("cores").and_then(Value::as_u64);
    match usage {
        Some(usage) => {
            let detail = cores
                .map(|cores| format!("{cores} logical processors · sysinfo"))
                .unwrap_or_else(|| "sysinfo".to_string());
            native_value(
                sampled_at,
                "sysinfo",
                format!("{usage:.0}%"),
                json!(usage),
                Some("%"),
                detail,
                json!({
                    "hardware.cpu.utilization": { "value": usage, "unit": "%", "state": "measured" }
                }),
            )
        }
        None => unavailable_value("sysinfo", "the native CPU sampler returned no utilization"),
    }
}

fn native_memory_value(telemetry: &Value) -> Value {
    let sampled_at = telemetry
        .get("sampledAtMs")
        .and_then(Value::as_u64)
        .unwrap_or_else(now_ms);
    let memory = &telemetry["memory"];
    let used = as_f64(&memory["usedBytes"]);
    let total = as_f64(&memory["totalBytes"]);
    let (Some(used), Some(total)) = (used, total) else {
        return unavailable_value(
            "sysinfo",
            "the native memory sampler returned incomplete bytes",
        );
    };
    let percent = if total > 0.0 {
        used / total * 100.0
    } else {
        0.0
    };
    native_value(
        sampled_at,
        "sysinfo",
        format!("{}/{}", bytes_gib(used), bytes_gib(total)),
        json!(percent),
        Some("%"),
        format!(
            "{} used of {} · {:.0}%",
            bytes_gib(used),
            bytes_gib(total),
            percent
        ),
        json!({
            "hardware.memory.used_bytes": { "value": used, "unit": "bytes", "state": "measured" },
            "hardware.memory.total_bytes": { "value": total, "unit": "bytes", "state": "measured" },
            "hardware.memory.percent": { "value": percent, "unit": "%", "state": "measured" },
        }),
    )
}

fn adapter_vendor(adapter: &Value) -> &str {
    adapter
        .pointer("/pci/vendorId")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn native_gpu_value(telemetry: &Value, dedicated: bool) -> Value {
    let sampled_at = telemetry
        .get("sampledAtMs")
        .and_then(Value::as_u64)
        .unwrap_or_else(now_ms);
    let Some(adapters) = telemetry.get("adapters").and_then(Value::as_array) else {
        return unavailable_value("DXGI", "the native sampler returned no adapters");
    };
    let adapter = adapters.iter().find(|adapter| {
        let dedicated_total = as_f64(&adapter["dedicatedTotalBytes"]).unwrap_or(0.0);
        let intel = adapter_vendor(adapter).eq_ignore_ascii_case("0x8086");
        if dedicated {
            dedicated_total > 0.0 && !intel
        } else {
            intel || dedicated_total == 0.0
        }
    });
    let Some(adapter) = adapter else {
        return unavailable_value(
            "DXGI",
            if dedicated {
                "no dedicated adapter was reported"
            } else {
                "no integrated adapter was reported"
            },
        );
    };
    let pool = if dedicated {
        &adapter["dedicated"]
    } else {
        &adapter["shared"]
    };
    let used = as_f64(&pool["usedBytes"]);
    let total = if dedicated {
        as_f64(&adapter["dedicatedTotalBytes"])
    } else {
        as_f64(&pool["budgetBytes"])
    };
    let Some(used) = used else {
        return unavailable_value("DXGI", "the adapter did not expose a memory usage counter");
    };
    let percent = match total {
        Some(total) if total > 0.0 => used / total * 100.0,
        _ => 0.0,
    };
    let name = adapter.get("name").and_then(Value::as_str).unwrap_or("GPU");
    let detail = match total {
        Some(total) if total > 0.0 => format!(
            "{name} · {} / {} · {}",
            bytes_gib(used),
            bytes_gib(total),
            if dedicated {
                "dedicated pool".to_string()
            } else {
                "WDDM shared budget (estimated)".to_string()
            }
        ),
        _ => format!("{name} · {} used", bytes_gib(used)),
    };
    json!({
        "state": "estimated",
        "sampledAt": sampled_at,
        "source": "dxgi",
        "label": format!("{percent:.0}%"),
        "value": percent,
        "unit": "%",
        "detail": detail,
        "channels": if dedicated {
            json!({
                "hardware.gpu.dedicated.memory_used_bytes": { "value": used, "unit": "bytes", "state": "measured" },
                "hardware.gpu.dedicated.memory_total_bytes": { "value": total, "unit": "bytes", "state": "measured" },
                "hardware.gpu.dedicated.memory_percent": { "value": percent, "unit": "%", "state": "estimated" },
            })
        } else {
            json!({
                "hardware.gpu.integrated.memory_used_bytes": { "value": used, "unit": "bytes", "state": "measured" },
                "hardware.gpu.integrated.memory_percent": { "value": percent, "unit": "%", "state": "estimated" },
            })
        },
        "messages": [],
    })
}

fn native_npu_value(telemetry: &Value) -> Value {
    let npu = &telemetry["npu"];
    let state = npu
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    if state == "unavailable" {
        return unavailable_value("PnP", "no NPU device node was reported");
    }
    let name = npu.get("name").and_then(Value::as_str).unwrap_or("NPU");
    json!({
        "state": "unavailable",
        "sampledAt": telemetry.get("sampledAtMs").and_then(Value::as_u64).unwrap_or_else(now_ms),
        "source": "PnP",
        "label": "present",
        "value": null,
        "detail": format!("{name} present · native sampler does not expose utilization; the Lattice host provides the measured NPU counter"),
        "channels": {
            "hardware.npu.status": { "value": "present", "state": "measured" },
        },
        "messages": [],
    })
}

fn has_adapter(telemetry: &Value, dedicated: bool) -> bool {
    telemetry
        .get("adapters")
        .and_then(Value::as_array)
        .is_some_and(|adapters| {
            adapters.iter().any(|adapter| {
                let dedicated_total = as_f64(&adapter["dedicatedTotalBytes"]).unwrap_or(0.0);
                let intel = adapter_vendor(adapter).eq_ignore_ascii_case("0x8086");
                if dedicated {
                    dedicated_total > 0.0 && !intel
                } else {
                    intel || dedicated_total == 0.0
                }
            })
        })
}

fn has_npu(telemetry: &Value) -> bool {
    !matches!(
        telemetry
            .pointer("/npu/state")
            .and_then(Value::as_str)
            .unwrap_or("unavailable"),
        "unavailable" | ""
    )
}

fn fallback_catalog_from(telemetry: &Value, include_lattice_owned: bool) -> Vec<Value> {
    let mut widgets = native_hardware_descriptors();
    // Only drop discrete/integrated GPU descriptors proven absent; keep
    // `hardware.npu` when Lattice is still starting so an NPU widget enabled in
    // Settings is never stripped during cold boot before PDH/Lattice warms up.
    widgets.retain(|widget| match widget.get("id").and_then(Value::as_str) {
        Some("hardware.gpu.dedicated") => has_adapter(telemetry, true),
        Some("hardware.gpu.integrated") => has_adapter(telemetry, false),
        Some("hardware.npu") => include_lattice_owned || has_npu(telemetry),
        _ => true,
    });
    for widget in &mut widgets {
        let id = widget.get("id").and_then(Value::as_str).unwrap_or("");
        let value = match id {
            "hardware.cpu" => Some(native_cpu_value(telemetry)),
            "hardware.memory" => Some(native_memory_value(telemetry)),
            "hardware.gpu.dedicated" => Some(native_gpu_value(telemetry, true)),
            "hardware.gpu.integrated" => Some(native_gpu_value(telemetry, false)),
            "hardware.npu" => Some(native_npu_value(telemetry)),
            _ => None,
        };
        if let Some(value) = value {
            widget["value"] = value;
        }
    }
    if include_lattice_owned {
        widgets.extend(lattice_owned_descriptors());
    }
    widgets
}

fn fallback_catalog(include_lattice_owned: bool) -> Vec<Value> {
    let telemetry = telemetry_sample_cached();
    fallback_catalog_from(&telemetry, include_lattice_owned)
}

/// The catalog is a descriptor surface, not a value surface. Stripping values
/// here prevents a cached fallback catalog from ever being rendered as fresh
/// telemetry; the snapshot is the only value source.
fn descriptors_only(mut widgets: Vec<Value>) -> Vec<Value> {
    for widget in &mut widgets {
        widget["value"] = unavailable_value(
            "widget-catalog",
            "the catalog carries descriptors; values are provided by the widget snapshot",
        );
    }
    widgets
}

fn filter_widgets(widgets: Vec<Value>, ids: &[String]) -> Vec<Value> {
    if ids.is_empty() {
        return Vec::new();
    }
    let requested: HashSet<&str> = ids.iter().map(String::as_str).collect();
    widgets
        .into_iter()
        .filter(|widget| {
            widget
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| requested.contains(id))
        })
        .collect()
}

fn fallback_snapshot(ids: &[String], port: Option<u16>, error: &str) -> Value {
    let widgets = filter_widgets(fallback_catalog(true), ids);
    json!({
        "schema": "nai.widgets.snapshot.v1",
        "generatedAt": now_ms(),
        "source": "native",
        "lattice": lattice_meta(port, false, false, Some(error)),
        "widgets": widgets,
        "missing": [],
    })
}

fn last_good() -> &'static Mutex<Option<(Instant, String, Value)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, String, Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// A very short shared-response cache. The toolbar and the Settings composer
/// request the same profile in the common case, so both surfaces reuse one
/// upstream snapshot instead of opening independent Lattice polls.
fn fresh_cache() -> &'static Mutex<Option<(Instant, String, Value)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, String, Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

const FRESH_CACHE_TTL_MS: u64 = 800;
const LUSI_METRICS_TTL_MS: u64 = 800;

#[derive(Clone, Debug, Default)]
struct LusiTelemetrySummary {
    online: bool,
    version: Option<String>,
    throughput_tps: Option<f64>,
    active_device: Option<String>,
    active_model: Option<String>,
    voice_pe_connected: bool,
    tts_ready: bool,
    tts_p50_ms: Option<f64>,
    ready_lanes: usize,
    total_lanes: usize,
}

fn read_lusi_discovery_record() -> Option<Value> {
    let mut candidates = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        candidates.push(
            std::path::PathBuf::from(local)
                .join("LUSI")
                .join("ModelsGateway")
                .join("models.json"),
        );
    }
    if let Some(pd) = std::env::var_os("PROGRAMDATA").filter(|v| !v.is_empty()) {
        candidates.push(
            std::path::PathBuf::from(pd)
                .join("LUSI")
                .join("runtime.json"),
        );
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
        {
            return Some(parsed);
        }
    }
    None
}

fn format_device_tag(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("npu") {
        Some("NPU".to_string())
    } else if lower.contains("gpu") || lower.contains("cuda") || lower.contains("vulkan") || lower.contains("dml") {
        Some("GPU".to_string())
    } else if lower.contains("cpu") {
        Some("CPU".to_string())
    } else {
        None
    }
}

fn parse_lusi_summary(record: &Value, overview: Option<&Value>) -> LusiTelemetrySummary {
    let mut summary = LusiTelemetrySummary::default();
    let state = record
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    summary.online = matches!(state.as_str(), "ready" | "running" | "live" | "online")
        || record
            .pointer("/readiness/engine/ok")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || overview.is_some();
    summary.version = record
        .get("version")
        .or_else(|| record.pointer("/readiness/engine/version"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);

    if let Some(lanes) = record.pointer("/readiness/lanes").and_then(Value::as_object) {
        summary.total_lanes = lanes.len();
        summary.ready_lanes = lanes
            .values()
            .filter(|lane| lane.get("ok").and_then(Value::as_bool).unwrap_or(false))
            .count();
        summary.tts_ready = lanes
            .get("tts")
            .and_then(|v| v.get("ok"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        summary.voice_pe_connected = lanes
            .get("voice_pe")
            .and_then(|v| v.get("executorConnected").or_else(|| v.get("ok")))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    }

    if let Some(ov) = overview {
        summary.tts_p50_ms = ov
            .pointer("/orchestrator/ttsLatencyMs/p50")
            .and_then(as_f64);
        if let Some(execs) = ov
            .pointer("/readiness/overall/connectedExecutors")
            .and_then(Value::as_array)
        {
            if execs.iter().any(|e| e.as_str() == Some("voicepe")) {
                summary.voice_pe_connected = true;
            }
            if execs.iter().any(|e| e.as_str() == Some("supertonic")) {
                summary.tts_ready = true;
            }
        }
        let mut best_tps: Option<f64> = None;
        let mut best_model: Option<String> = None;
        let mut best_dev: Option<String> = None;
        if let Some(chat_dev) = ov
            .pointer("/readiness/lanes/chat/actualPhysicalDevice")
            .or_else(|| ov.pointer("/readiness/lanes/chat/device"))
            .and_then(Value::as_str)
            .and_then(format_device_tag)
        {
            best_dev = Some(chat_dev);
        }
        if let Some(chat_model) = ov
            .pointer("/readiness/lanes/chat/model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            best_model = Some(chat_model.to_string());
        }
        if let Some(models) = ov.get("loadedModels").and_then(Value::as_array) {
            let mut active_chat_tps: Option<(String, f64)> = None;
            let mut latest_any_tps: Option<(String, f64)> = None;

            for m in models {
                let workload = m.get("workload").and_then(Value::as_str).unwrap_or("");
                let is_voice_pe = workload == "voice_pe.audio"
                    || m.get("id").and_then(Value::as_str) == Some("lusi-aec3");
                if is_voice_pe {
                    continue;
                }
                let model_dev = m
                    .get("deviceClass")
                    .or_else(|| m.get("physicalResourceId"))
                    .and_then(Value::as_str)
                    .and_then(format_device_tag);
                let last_used = m
                    .get("lastUsedUtc")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();

                if let Some(tps) = m
                    .get("lastTokensPerSec")
                    .or_else(|| m.get("tokensPerSec"))
                    .or_else(|| m.get("tokPerSec"))
                    .and_then(as_f64)
                    && tps >= 0.0
                {
                    let is_active_chat = workload == "chat.interactive"
                        && (best_dev.is_none() || model_dev == best_dev);
                    if is_active_chat
                        && active_chat_tps
                            .as_ref()
                            .is_none_or(|(prev_ts, _)| last_used >= *prev_ts)
                    {
                        active_chat_tps = Some((last_used.clone(), tps));
                    }
                    if latest_any_tps
                        .as_ref()
                        .is_none_or(|(prev_ts, _)| last_used >= *prev_ts)
                    {
                        latest_any_tps = Some((last_used, tps));
                    }
                }
                if (best_model.is_none() || best_dev.is_none())
                    && m.get("residencyState").and_then(Value::as_str) != Some("ABSENT")
                {
                    if best_model.is_none() {
                        best_model = m
                            .get("displayName")
                            .or_else(|| m.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    if best_dev.is_none() {
                        best_dev = model_dev;
                    }
                }
            }
            best_tps = active_chat_tps
                .map(|(_, tps)| tps)
                .or_else(|| latest_any_tps.map(|(_, tps)| tps));
        }
        summary.throughput_tps = best_tps;
        summary.active_model = best_model;
        summary.active_device = best_dev;
    }

    if summary.active_device.is_none() {
        summary.active_device = record
            .pointer("/readiness/lanes/chat/device")
            .or_else(|| record.pointer("/readiness/lanes/tts/actualPhysicalDevice"))
            .or_else(|| record.pointer("/readiness/lanes/tts/device"))
            .and_then(Value::as_str)
            .and_then(format_device_tag);
    }
    if summary.active_model.is_none() {
        summary.active_model = record
            .pointer("/readiness/lanes/chat/model")
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    summary
}

async fn lusi_live_summary() -> Option<LusiTelemetrySummary> {
    static CACHE: OnceLock<Mutex<Option<(Instant, LusiTelemetrySummary)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, summary)) = guard.as_ref()
        && at.elapsed() < Duration::from_millis(LUSI_METRICS_TTL_MS)
    {
        return Some(summary.clone());
    }

    let record = read_lusi_discovery_record()?;
    let port = record.get("port").and_then(Value::as_u64).filter(|p| (1..=65535).contains(p));
    let token = record
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let overview = if let Some(port) = port {
        let url = format!("http://127.0.0.1:{port}/v1/orchestrator/overview");
        let mut req = http().get(&url).timeout(Duration::from_millis(350));
        if let Some(tok) = token {
            req = req.bearer_auth(tok);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => resp.json::<Value>().await.ok(),
            _ => None,
        }
    } else {
        None
    };

    let summary = parse_lusi_summary(&record, overview.as_ref());
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), summary.clone()));
    }
    Some(summary)
}

fn format_tps_label(tps: f64) -> String {
    if tps >= 100.0 {
        format!("{tps:.0} tok/s")
    } else {
        format!("{tps:.1} tok/s")
    }
}

fn apply_lusi_enrichment(snapshot: &mut Value, summary: &LusiTelemetrySummary) {
    let Some(widgets) = snapshot.get_mut("widgets").and_then(Value::as_array_mut) else {
        return;
    };
    for widget in widgets {
        let Some(id) = widget.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id != "inference.lusi" {
            continue;
        }
        let Some(val) = widget.get_mut("value").and_then(Value::as_object_mut) else {
            continue;
        };
        let existing_tps = val
            .get("channels")
            .and_then(|c| c.get("inference.lusi.throughput_tps"))
            .and_then(|c| c.get("value"))
            .and_then(as_f64)
            .filter(|v| *v > 0.0);
        let tps = summary.throughput_tps.or(existing_tps).unwrap_or(0.0);
        let tps_label = format_tps_label(tps);

        val.insert("messages".to_string(), json!([]));
        val.insert("label".to_string(), json!(tps_label));
        val.insert("value".to_string(), json!(tps));
        val.insert("unit".to_string(), json!("tok/s"));
        if val.get("state").and_then(Value::as_str) != Some("measured") && summary.online {
            val.insert("state".to_string(), json!("measured"));
        }

        let channels = val
            .entry("channels")
            .or_insert_with(|| json!({}))
            .as_object_mut();
        if let Some(ch) = channels {
            ch.insert(
                "inference.lusi.throughput_tps".to_string(),
                json!({ "value": tps, "unit": "tok/s", "state": "measured" }),
            );
            if let Some(ref dev) = summary.active_device {
                ch.insert(
                    "inference.lusi.active_device".to_string(),
                    json!({ "value": dev, "state": "measured" }),
                );
            }
            if let Some(ref model) = summary.active_model {
                ch.insert(
                    "inference.lusi.active_model".to_string(),
                    json!({ "value": model, "state": "measured" }),
                );
            }
            ch.insert(
                "inference.lusi.voice_pe".to_string(),
                json!({ "value": summary.voice_pe_connected, "state": "measured" }),
            );
            ch.insert(
                "inference.lusi.tts_ready".to_string(),
                json!({ "value": summary.tts_ready, "state": "measured" }),
            );
            if let Some(p50) = summary.tts_p50_ms {
                ch.insert(
                    "inference.lusi.tts_p50_ms".to_string(),
                    json!({ "value": p50, "unit": "ms", "state": "measured" }),
                );
            }
        }

        let mut parts = Vec::new();
        if let Some(ref ver) = summary.version {
            parts.push(format!("LUSI v{ver}"));
        } else {
            parts.push("LUSI".to_string());
        }
        parts.push(tps_label.clone());
        if let Some(ref model) = summary.active_model {
            if let Some(ref dev) = summary.active_device {
                parts.push(format!("{model} ({dev})"));
            } else {
                parts.push(model.clone());
            }
        } else if let Some(ref dev) = summary.active_device {
            parts.push(dev.clone());
        }
        if summary.voice_pe_connected {
            parts.push("Voice PE connected".to_string());
        }
        if summary.tts_ready {
            if let Some(p50) = summary.tts_p50_ms {
                parts.push(format!("Supertonic TTS ({p50:.0} ms p50)"));
            } else {
                parts.push("Supertonic TTS ready".to_string());
            }
        }
        if summary.total_lanes > 0 {
            parts.push(format!("{}/{} lanes ready", summary.ready_lanes, summary.total_lanes));
        }
        val.insert("detail".to_string(), json!(parts.join(" · ")));
    }
}

async fn fetch_json(url: &str, timeout_ms: u64) -> Result<Value, String> {
    let response = http()
        .get(url)
        .timeout(Duration::from_millis(timeout_ms))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| format!("NAI Lattice host is unreachable: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "NAI Lattice host returned HTTP {} for {url}",
            response.status()
        ));
    }
    response
        .json::<Value>()
        .await
        .map_err(|error| format!("NAI Lattice widget payload is invalid JSON: {error}"))
}

/// One multiplexed toolbar snapshot for every visible widget.
pub async fn snapshot(ids: Vec<String>) -> Value {
    let ids = sanitize_ids(&ids);
    if ids.is_empty() {
        return json!({
            "schema": "nai.widgets.snapshot.v1",
            "generatedAt": now_ms(),
            "source": "none",
            "lattice": lattice_meta(
                endpoint_host_control_port(),
                false,
                false,
                None,
            ),
            "widgets": [],
            "missing": [],
        });
    }
    let cache_key = ids.join(",");
    if let Ok(guard) = fresh_cache().lock() {
        if let Some((at, key, value)) = guard.as_ref() {
            if key == &cache_key && at.elapsed() < Duration::from_millis(FRESH_CACHE_TTL_MS) {
                return value.clone();
            }
        }
    }
    let port = endpoint_host_control_port();
    let Some(port) = port else {
        return fallback_snapshot(
            &ids,
            None,
            "NAI Lattice host endpoint is not published; hardware widgets use the native sampler",
        );
    };
    let url = format!(
        "http://127.0.0.1:{port}/lattice/api/widgets/snapshot?ids={}",
        percent_encode(&ids.join(","))
    );
    match fetch_json(&url, SNAPSHOT_TIMEOUT_MS).await {
        Ok(mut value) => {
            let Some(returned) = value.get("widgets").and_then(Value::as_array) else {
                return fallback_snapshot(&ids, Some(port), "widget snapshot has no widgets array");
            };
            // A host that answers but returns none of the requested widgets is
            // not a successful measurement; use the honest native fallback.
            if returned.is_empty() {
                let missing = value
                    .get("missing")
                    .and_then(Value::as_array)
                    .map(|missing| missing.len())
                    .unwrap_or(0);
                if missing >= ids.len() {
                    return fallback_snapshot(
                        &ids,
                        Some(port),
                        "widget snapshot returned none of the requested widgets",
                    );
                }
            }
            value["source"] = json!("lattice");
            value["lattice"] = lattice_meta(Some(port), true, false, None);
            if ids.iter().any(|id| id == "inference.lusi")
                && let Some(summary) = lusi_live_summary().await
            {
                apply_lusi_enrichment(&mut value, &summary);
            }
            if let Ok(mut cache) = last_good().lock() {
                *cache = Some((Instant::now(), cache_key.clone(), value.clone()));
            }
            if let Ok(mut cache) = fresh_cache().lock() {
                *cache = Some((Instant::now(), cache_key, value.clone()));
            }
            value
        }
        Err(error) => {
            // A slow host tick must not blank the toolbar. A 15 s last-good
            // snapshot is served as stale with the real transport error.
            if let Ok(guard) = last_good().lock() {
                if let Some((at, key, value)) = guard.as_ref() {
                    // Never serve a last-good snapshot from a different widget
                    // profile: it would show stale values for widgets the user
                    // just removed or replaced.
                    if key == &cache_key && at.elapsed() < Duration::from_millis(LAST_GOOD_TTL_MS) {
                        let mut stale = value.clone();
                        stale["lattice"] = lattice_meta(Some(port), true, true, Some(&error));
                        return stale;
                    }
                }
            }
            fallback_snapshot(&ids, Some(port), &error)
        }
    }
}

/// Synchronous wrapper safe to invoke from any thread (inside or outside a Tokio runtime).
pub fn snapshot_blocking(ids: Vec<String>) -> Value {
    let fallback_ids = ids.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    widget_tokio_runtime().spawn(async move {
        let _ = tx.send(snapshot(ids).await);
    });
    rx.recv_timeout(BLOCKING_WAIT_TIMEOUT).unwrap_or_else(|_| {
        let sanitized = sanitize_ids(&fallback_ids);
        fallback_snapshot(
            &sanitized,
            endpoint_host_control_port(),
            "widget snapshot request timed out",
        )
    })
}

/// Merge the host-owned module toolbar specs (`/lattice/api/modules`) into the
/// widget catalog. The host owns each module's `ticker` definition and its
/// `moduleType`; NAI OS must render that data, never redeclare it here.
///
/// This runs only on catalog refresh (15 s cache), never on the toolbar
/// snapshot path, and failure is non-fatal: the toolbar keeps the descriptors
/// from `/api/widgets` and simply has no ticker metadata to show.
async fn merge_module_toolbar_specs(value: &mut Value, port: u16) {
    let url = format!("http://127.0.0.1:{port}/lattice/api/modules");
    let Ok(modules) = fetch_json(&url, CATALOG_TIMEOUT_MS).await else {
        return;
    };
    let Some(module_list) = modules.get("modules").and_then(Value::as_array) else {
        return;
    };

    let mut specs: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    for module in module_list {
        let module_type = module
            .get("moduleType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(widgets) = module
            .get("toolbar")
            .and_then(|toolbar| toolbar.get("widgets"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for widget in widgets {
            let Some(id) = widget.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut spec = serde_json::Map::new();
            spec.insert("moduleType".to_string(), json!(module_type));
            if let Some(ticker) = widget.get("ticker") {
                spec.insert("ticker".to_string(), ticker.clone());
            }
            specs.insert(id.to_string(), Value::Object(spec));
        }
    }

    let Some(widgets) = value.get_mut("widgets").and_then(Value::as_array_mut) else {
        return;
    };
    for widget in widgets {
        let Some(id) = widget.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(spec) = specs.get(id).and_then(Value::as_object) else {
            continue;
        };
        let Some(target) = widget.as_object_mut() else {
            continue;
        };
        for (key, extra) in spec {
            target.insert(key.clone(), extra.clone());
        }
    }
}

/// Full catalog for the Settings composer. Uses the same host endpoint as the
/// toolbar, with a native fallback that marks Lattice-owned providers honestly.
pub async fn catalog() -> Value {
    static CACHE: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, value)) = guard.as_ref() {
            let ttl_ms = if value.get("source").and_then(Value::as_str) == Some("lattice") {
                CATALOG_CACHE_TTL_MS
            } else {
                2_000
            };
            if at.elapsed() < Duration::from_millis(ttl_ms) {
                return value.clone();
            }
        }
    }
    let port = endpoint_host_control_port();
    let value = match port {
        Some(port) => {
            let url = format!("http://127.0.0.1:{port}/lattice/api/widgets");
            match fetch_json(&url, CATALOG_TIMEOUT_MS).await {
                Ok(mut value) => {
                    if value.get("widgets").and_then(Value::as_array).is_none() {
                        json!({
                            "schema": "nai.widgets.catalog.v1",
                            "generatedAt": now_ms(),
                            "source": "native",
                            "lattice": lattice_meta(Some(port), true, false, Some("widget catalog has no widgets array")),
                            "widgets": descriptors_only(fallback_catalog(true)),
                        })
                    } else {
                        // The host catalog intentionally carries descriptors
                        // only; module ticker specs live on /api/modules.
                        merge_module_toolbar_specs(&mut value, port).await;
                        value["source"] = json!("lattice");
                        value["lattice"] = lattice_meta(Some(port), true, false, None);
                        value
                    }
                }
                Err(error) => json!({
                    "schema": "nai.widgets.catalog.v1",
                    "generatedAt": now_ms(),
                    "source": "native",
                    "lattice": lattice_meta(Some(port), false, false, Some(&error)),
                    "widgets": descriptors_only(fallback_catalog(true)),
                }),
            }
        }
        None => json!({
            "schema": "nai.widgets.catalog.v1",
            "generatedAt": now_ms(),
            "source": "native",
            "lattice": lattice_meta(
                None,
                false,
                false,
                Some("NAI Lattice host endpoint is not published; hardware widgets use the native sampler"),
            ),
            "widgets": descriptors_only(fallback_catalog(true)),
        }),
    };
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), value.clone()));
    }
    value
}

/// Synchronous wrapper safe to invoke from any thread (inside or outside a Tokio runtime).
pub fn catalog_blocking() -> Value {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    widget_tokio_runtime().spawn(async move {
        let _ = tx.send(catalog().await);
    });
    rx.recv_timeout(BLOCKING_WAIT_TIMEOUT).unwrap_or_else(|_| {
        json!({
            "schema": "nai.widgets.catalog.v1",
            "generatedAt": now_ms(),
            "source": "native",
            "lattice": lattice_meta(
                endpoint_host_control_port(),
                false,
                false,
                Some("widget catalog request timed out"),
            ),
            "widgets": descriptors_only(fallback_catalog(true)),
        })
    })
}

/// Minimal percent encoding for the comma-separated id list. Widget ids only
/// contain `[a-z0-9._-]`, but encoding keeps the query unambiguous.
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b',' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{:02X}", *byte)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_telemetry() -> Value {
        json!({
            "schema": "nai.telemetry/v1",
            "sampledAtMs": 1_700_000_000_000u64,
            "cpu": { "usagePercent": 52.0, "cores": 24 },
            "memory": { "usedBytes": 75_000_000_000u64, "totalBytes": 136_000_000_000u64 },
            "adapters": [
                {
                    "name": "RTX 4090",
                    "pci": { "vendorId": "0x10DE" },
                    "dedicatedTotalBytes": 25_000_000_000u64,
                    "dedicated": { "usedBytes": 2_000_000_000u64, "state": "measured" },
                    "shared": { "state": "unavailable" }
                },
                {
                    "name": "Intel Graphics",
                    "pci": { "vendorId": "0x8086" },
                    "dedicatedTotalBytes": 0u64,
                    "dedicated": { "state": "unavailable" },
                    "shared": { "usedBytes": 3_000_000_000u64, "budgetBytes": 100_000_000_000u64, "state": "measured" }
                }
            ],
            "npu": { "state": "present", "name": "Intel AI Boost" }
        })
    }

    #[test]
    fn ids_are_bounded_deduplicated_and_typed() {
        let ids = sanitize_ids(&[
            "hardware.cpu".to_string(),
            "hardware.cpu".to_string(),
            "../evil".to_string(),
            "HARDWARE.CPU".to_string(),
            "".to_string(),
            "inference.lusi".to_string(),
        ]);
        assert_eq!(
            ids,
            vec!["hardware.cpu".to_string(), "inference.lusi".to_string()]
        );
    }

    #[test]
    fn native_fallback_maps_real_hardware_and_never_fakes_inference() {
        let telemetry = test_telemetry();
        let cpu = native_cpu_value(&telemetry);
        assert_eq!(cpu["state"], "measured");
        assert_eq!(cpu["label"], "52%");
        let memory = native_memory_value(&telemetry);
        assert_eq!(memory["state"], "measured");
        assert!(memory["label"].as_str().unwrap().contains("G"));
        let dgpu = native_gpu_value(&telemetry, true);
        assert_eq!(dgpu["state"], "estimated");
        assert_eq!(dgpu["source"], "dxgi");
        let igpu = native_gpu_value(&telemetry, false);
        assert_eq!(igpu["state"], "estimated");
        let npu = native_npu_value(&telemetry);
        assert_eq!(npu["state"], "unavailable");
        assert_eq!(npu["label"], "present");

        let catalog = fallback_catalog_from(&telemetry, true);
        let ids: Vec<&str> = catalog
            .iter()
            .filter_map(|widget| widget["id"].as_str())
            .collect();
        assert!(ids.contains(&"hardware.cpu"));
        assert!(ids.contains(&"hardware.memory"));
        assert!(ids.contains(&"hardware.gpu.dedicated"));
        assert!(ids.contains(&"hardware.gpu.integrated"));
        assert!(ids.contains(&"hardware.npu"));
        let owned = lattice_owned_descriptors();
        assert!(
            owned.is_empty(),
            "Lattice module specs come from the fabric host, not NAI OS"
        );
    }

    #[test]
    fn fallback_snapshot_filters_to_requested_ids() {
        let telemetry = test_telemetry();
        let widgets = filter_widgets(
            fallback_catalog_from(&telemetry, true),
            &["hardware.cpu".to_string()],
        );
        assert_eq!(widgets.len(), 1);
        assert_eq!(widgets[0]["id"], "hardware.cpu");
        assert_eq!(widgets[0]["value"]["state"], "measured");
    }

    #[test]
    fn absent_accelerators_are_not_offered_as_empty_chips() {
        let telemetry = json!({
            "sampledAtMs": 1_700_000_000_000u64,
            "cpu": { "usagePercent": 10.0, "cores": 8 },
            "memory": { "usedBytes": 1_000_000_000u64, "totalBytes": 8_000_000_000u64 },
            "adapters": [],
            "npu": { "state": "unavailable" }
        });
        let catalog = fallback_catalog_from(&telemetry, false);
        let ids: Vec<&str> = catalog
            .iter()
            .filter_map(|widget| widget["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["hardware.cpu", "hardware.memory"]);
    }

    #[test]
    fn endpoint_port_reads_manifest_and_falls_back_to_8787_when_present() {
        let temp = std::env::temp_dir().join(format!(
            "nai-lattice-widgets-port-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("v1")).expect("create temp lattice dir");

        assert_eq!(endpoint_host_control_port_in(&temp), None);

        std::fs::write(temp.join("active.json"), "{}").expect("write active.json");
        assert_eq!(endpoint_host_control_port_in(&temp), Some(8787));

        std::fs::write(temp.join("v1").join("endpoint.json"), "{}")
            .expect("write endpoint.json without port");
        assert_eq!(endpoint_host_control_port_in(&temp), Some(8787));

        std::fs::write(
            temp.join("v1").join("endpoint.json"),
            r#"{"control_http_port": 9123}"#,
        )
        .expect("write endpoint.json with port");
        assert_eq!(endpoint_host_control_port_in(&temp), Some(9123));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn enrich_lusi_widget_replaces_standby_messages_with_tok_s() {
        let mut snap = json!({
            "widgets": [{
                "id": "inference.lusi",
                "value": {
                    "state": "measured",
                    "label": "active",
                    "channels": {
                        "inference.lusi.status": { "value": "active", "state": "measured" }
                    },
                    "messages": ["browser.offload@standby · chat.interactive@standby"]
                }
            }]
        });
        let summary = LusiTelemetrySummary {
            online: true,
            version: Some("0.8.95".to_string()),
            throughput_tps: Some(42.6),
            active_device: Some("NPU".to_string()),
            active_model: Some("Aion Chat".to_string()),
            voice_pe_connected: true,
            tts_ready: true,
            tts_p50_ms: Some(779.5),
            ready_lanes: 12,
            total_lanes: 12,
        };
        apply_lusi_enrichment(&mut snap, &summary);
        let val = &snap["widgets"][0]["value"];
        assert_eq!(val["label"], "42.6 tok/s");
        assert_eq!(val["messages"], json!([]));
        assert_eq!(val["channels"]["inference.lusi.throughput_tps"]["value"], 42.6);
        assert_eq!(val["channels"]["inference.lusi.active_device"]["value"], "NPU");
        assert_eq!(val["channels"]["inference.lusi.voice_pe"]["value"], true);
        assert!(val["detail"].as_str().unwrap().contains("42.6 tok/s"));
    }
}
