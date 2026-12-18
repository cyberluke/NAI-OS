//! Logical audio-device classification.
//!
//! Turns raw Windows Core Audio endpoints into NAI logical kinds and device
//! families. Display-name string matching is only one signal and never the
//! only source of truth: endpoint form factor, device enumerator, manufacturer
//! and interface friendly name are all considered, and every classification
//! carries confidence + provenance evidence so a misclassification can be
//! diagnosed (and later overridden) instead of silently trusted.

/// Windows `EndpointFormFactor` values (windows crate `Win32::Media::Audio`).
pub const FF_REMOTE_NETWORK_DEVICE: u32 = 0;
pub const FF_SPEAKERS: u32 = 1;
pub const FF_LINE_LEVEL: u32 = 2;
pub const FF_HEADPHONES: u32 = 3;
pub const FF_MICROPHONE: u32 = 4;
pub const FF_HEADSET: u32 = 5;
pub const FF_HANDSET: u32 = 6;
pub const FF_UNKNOWN_DIGITAL_PASSTHROUGH: u32 = 7;
pub const FF_SPDIF: u32 = 8;
pub const FF_DIGITAL_AUDIO_DISPLAY_DEVICE: u32 = 9; // HDMI / display audio
pub const FF_UNKNOWN_FORM_FACTOR: u32 = 10;

/// NAI logical device kinds (see `MediaDevice.logicalKind`).
pub const KIND_TV_DISPLAY: &str = "tv-display";
pub const KIND_HEADSET: &str = "headset";
pub const KIND_SPEAKERS: &str = "speakers";
pub const KIND_MICROPHONE: &str = "microphone";
pub const KIND_ONBOARD_AUDIO: &str = "onboard-audio";
pub const KIND_PRO_AUDIO: &str = "pro-audio";
pub const KIND_VIRTUAL_ROUTER: &str = "virtual-router";
pub const KIND_VR: &str = "vr";
pub const KIND_DIGITAL: &str = "digital";
pub const KIND_UNKNOWN: &str = "unknown";

pub fn form_factor_label(form_factor: u32) -> &'static str {
    match form_factor {
        FF_REMOTE_NETWORK_DEVICE => "RemoteNetworkDevice",
        FF_SPEAKERS => "Speakers",
        FF_LINE_LEVEL => "LineLevel",
        FF_HEADPHONES => "Headphones",
        FF_MICROPHONE => "Microphone",
        FF_HEADSET => "Headset",
        FF_HANDSET => "Handset",
        FF_UNKNOWN_DIGITAL_PASSTHROUGH => "UnknownDigitalPassthrough",
        FF_SPDIF => "SPDIF",
        FF_DIGITAL_AUDIO_DISPLAY_DEVICE => "DigitalAudioDisplayDevice",
        FF_UNKNOWN_FORM_FACTOR => "UnknownFormFactor",
        _ => "UnknownFormFactor",
    }
}

/// Raw signals available for classification.
#[derive(Debug, Clone, Default)]
pub struct DeviceSignals {
    pub name: String,
    pub form_factor: Option<u32>,
    pub manufacturer: Option<String>,
    pub interface_friendly_name: Option<String>,
    pub enumerator: Option<String>,
    pub device_desc: Option<String>,
}

/// Result of classifying one endpoint.
#[derive(Debug, Clone)]
pub struct Classification {
    pub kind: String,
    pub family: Option<String>,
    pub family_label: String,
    pub confidence: u8,
    pub evidence: Vec<String>,
}

fn push_evidence(evidence: &mut Vec<String>, fmt: std::fmt::Arguments<'_>) {
    evidence.push(format!("{fmt}"));
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    let lower = haystack.to_lowercase();
    needles.iter().any(|n| lower.contains(n))
}

/// Classify one endpoint using the full signal set.
pub fn classify(signals: &DeviceSignals) -> Classification {
    let mut evidence: Vec<String> = Vec::new();
    let name = signals.name.to_lowercase();
    let iface = signals
        .interface_friendly_name
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    let enumerator = signals.enumerator.as_deref().unwrap_or("").to_lowercase();
    let manufacturer = signals.manufacturer.as_deref().unwrap_or("").to_lowercase();
    let device_desc = signals.device_desc.as_deref().unwrap_or("").to_lowercase();
    let ff = signals.form_factor;

    let mut confidence: u8 = 30;
    let mut kind = KIND_UNKNOWN.to_string();
    let mut family: Option<String> = None;

    // ── Vendor/hardware family identity (strongest signal when present) ──
    let family_signals: &[(&str, &str, &[&str])] = &[
        // Virtual routing software.
        (
            "voicemeeter",
            "Voicemeeter",
            &["voicemeeter", "vaio", " voicemeeter ", "aux input"],
        ),
        // RME professional interfaces.
        (
            "rme",
            "RME",
            &["rme", "hdspe", "raydat", "fireface", "madiface", "digiface"],
        ),
        // VR audio devices.
        ("oculus", "Oculus", &["oculus", "quest"]),
        // Plantronics / Poly headsets.
        (
            "plantronics",
            "Plantronics",
            &[
                "plantronics",
                "poly blackwire",
                "blackwire",
                "savi",
                "voyager",
            ],
        ),
        // Onboard audio codecs.
        ("realtek", "Realtek", &["realtek", "alc8", "alc9"]),
        // NVIDIA display audio.
        ("nvidia", "NVIDIA", &["nvidia", "rtx", "gtx"]),
        // AMD display audio.
        ("amd", "AMD", &["amd", "radeon", "ryzen"]),
        // Focusrite/other USB pro interfaces.
        ("focusrite", "Focusrite", &["focusrite", "scarlett"]),
    ];

    for (key, label, needles) in family_signals {
        if contains_any(&name, needles)
            || contains_any(&iface, needles)
            || contains_any(&manufacturer, needles)
        {
            family = Some((*key).to_string());
            push_evidence(
                &mut evidence,
                format_args!("family:{label} (name/interface/manufacturer)"),
            );
            confidence += 30;
            break;
        }
    }

    // ── Form factor is the structural source of truth ─────────────────────
    if let Some(ff) = ff {
        push_evidence(
            &mut evidence,
            format_args!("formFactor:{}", form_factor_label(ff)),
        );
        confidence += 25;
        match ff {
            FF_REMOTE_NETWORK_DEVICE => {
                kind = KIND_UNKNOWN.to_string();
            }
            FF_SPEAKERS => kind = KIND_SPEAKERS.to_string(),
            FF_HEADPHONES => kind = KIND_HEADSET.to_string(),
            FF_MICROPHONE => kind = KIND_MICROPHONE.to_string(),
            FF_HEADSET => kind = KIND_HEADSET.to_string(),
            FF_HANDSET => kind = KIND_HEADSET.to_string(),
            FF_LINE_LEVEL => {
                // Line-level endpoints are usually pro-audio patch bays or
                // analog IO of an interface.
                kind = if family.as_deref() == Some("rme") {
                    KIND_PRO_AUDIO.to_string()
                } else {
                    KIND_UNKNOWN.to_string()
                };
            }
            FF_SPDIF | FF_UNKNOWN_DIGITAL_PASSTHROUGH => {
                kind = if family.as_deref() == Some("rme") {
                    KIND_PRO_AUDIO.to_string()
                } else {
                    KIND_DIGITAL.to_string()
                };
            }
            FF_DIGITAL_AUDIO_DISPLAY_DEVICE => {
                // HDMI/display audio: prefer TV/display semantics when the
                // endpoint names carry display hints, otherwise generic HDMI.
                kind = if contains_any(
                    &name,
                    &[
                        "tv", "display", "monitor", "hdmi", "samsung", "lg ", "sony", "philips",
                    ],
                ) || contains_any(&iface, &["tv", "display", "monitor", "hdmi"])
                {
                    KIND_TV_DISPLAY.to_string()
                } else {
                    KIND_DIGITAL.to_string()
                };
            }
            _ => {}
        }
    }

    // ── Enumerator confirms hardware identity ─────────────────────────────
    if !enumerator.is_empty() {
        push_evidence(&mut evidence, format_args!("enumerator:{enumerator}"));
        if enumerator.contains("usb") {
            confidence += 5;
        }
        if enumerator.contains("hdaudio") {
            confidence += 5;
            if kind == KIND_UNKNOWN {
                kind = KIND_ONBOARD_AUDIO.to_string();
            }
        }
    }

    // ── Device description adds a structural signal when present ──────────
    if !device_desc.is_empty() {
        push_evidence(&mut evidence, format_args!("deviceDesc:{device_desc}"));
        if contains_any(
            &device_desc,
            &[
                "microphone",
                "mic ",
                "headset",
                "headphone",
                "speaker",
                "hdmi",
                "spdif",
                "digital",
            ],
        ) {
            confidence += 5;
        }
    }

    // ── Virtual router / loopback names are unambiguous ───────────────────
    if family.as_deref() == Some("voicemeeter") {
        kind = KIND_VIRTUAL_ROUTER.to_string();
        confidence = confidence.max(85);
    }

    // ── RME endpoints belong to the pro-audio family regardless of shape ──
    if family.as_deref() == Some("rme") {
        kind = KIND_PRO_AUDIO.to_string();
        confidence = confidence.max(85);
    }

    // ── Oculus virtual device ─────────────────────────────────────────────
    if family.as_deref() == Some("oculus") {
        kind = KIND_VR.to_string();
        confidence = confidence.max(85);
    }

    // ── Plantronics/Poly headset pairing ──────────────────────────────────
    if family.as_deref() == Some("plantronics") {
        kind = KIND_HEADSET.to_string();
        confidence = confidence.max(75);
    }

    // ── Realtek onboard ───────────────────────────────────────────────────
    if family.as_deref() == Some("realtek") {
        // Headset/headphones form factor on a Realtek codec is still a
        // headset, but plain speaker endpoints are onboard audio.
        if kind != KIND_HEADSET && kind != KIND_MICROPHONE {
            kind = KIND_ONBOARD_AUDIO.to_string();
        }
        confidence = confidence.max(70);
    }

    // ── Digital endpoints with no family: keep "digital" ──────────────────
    if kind == KIND_UNKNOWN && matches!(ff, Some(FF_SPDIF | FF_UNKNOWN_DIGITAL_PASSTHROUGH)) {
        kind = KIND_DIGITAL.to_string();
    }

    // Fallback: name/description hints for endpoints without a form factor report.
    if kind == KIND_UNKNOWN {
        if contains_any(&name, &["microphone", "mic "])
            || contains_any(&device_desc, &["microphone", "mic "])
        {
            kind = KIND_MICROPHONE.to_string();
            push_evidence(&mut evidence, format_args!("nameHint:microphone"));
        } else if contains_any(&name, &["headset", "headphone"])
            || contains_any(&device_desc, &["headset", "headphone"])
        {
            kind = KIND_HEADSET.to_string();
            push_evidence(&mut evidence, format_args!("nameHint:headset"));
        }
    }

    // ── Base provenance: every classification carries evidence ────────────
    // Consumers render evidence as-is, so an endpoint with no recognized
    // signal still records the raw name (or an explicit no-signals marker)
    // instead of an empty provenance list.
    if evidence.is_empty() {
        let raw = signals.name.trim();
        push_evidence(
            &mut evidence,
            format_args!("name:{}", if raw.is_empty() { "<no-signals>" } else { raw }),
        );
    }

    let family_label = family
        .as_deref()
        .map(|f| {
            family_signals
                .iter()
                .find(|(key, _, _)| *key == f)
                .map(|(_, label, _)| *label)
                .unwrap_or(f)
        })
        .unwrap_or("")
        .to_string();

    Classification {
        kind,
        family,
        family_label,
        confidence: confidence.min(100),
        evidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(name: &str, ff: Option<u32>) -> DeviceSignals {
        DeviceSignals {
            name: name.to_string(),
            form_factor: ff,
            ..Default::default()
        }
    }

    #[test]
    fn classifies_voicemeeter_as_virtual_router() {
        let c = classify(&sig(
            "Voicemeeter In 3 (VB-Audio VoiceMeeter VAIO)",
            Some(FF_SPEAKERS),
        ));
        assert_eq!(c.kind, KIND_VIRTUAL_ROUTER);
        assert_eq!(c.family.as_deref(), Some("voicemeeter"));
    }

    #[test]
    fn classifies_rme_as_pro_audio() {
        let c = classify(&sig("ADAT (RME HDSPe RayDAT)", Some(FF_SPDIF)));
        assert_eq!(c.kind, KIND_PRO_AUDIO);
        assert_eq!(c.family.as_deref(), Some("rme"));
        assert!(c.confidence >= 85);
    }

    #[test]
    fn classifies_oculus_as_vr() {
        let c = classify(&sig("Oculus Virtual Audio Device", Some(FF_SPEAKERS)));
        assert_eq!(c.kind, KIND_VR);
    }

    #[test]
    fn hdmi_with_display_hint_is_tv() {
        let c = classify(&sig(
            "Samsung Q80T (HDMI)",
            Some(FF_DIGITAL_AUDIO_DISPLAY_DEVICE),
        ));
        assert_eq!(c.kind, KIND_TV_DISPLAY);
    }

    #[test]
    fn evidence_is_never_empty() {
        let c = classify(&sig("Some Device", None));
        assert!(!c.evidence.is_empty());
        assert!(c.confidence <= 100);
    }
}
