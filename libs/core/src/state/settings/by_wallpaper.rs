#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct WallpaperInstanceSettings {
    /// playback speed for video backgrounds
    pub playback_speed: PlaybackSpeed,
    /// will flip the image/video vertically
    pub flip_vertical: bool,
    /// will flip the image/video horizontally
    pub flip_horizontal: bool,
    /// blur factor to apply to the image
    pub blur: u32,
    /// method to fill the monitor background
    pub object_fit: ObjectFit,
    /// position of the background
    pub object_position: ObjectPosition,
    /// number between 0 and 2
    pub saturation: f32,
    /// number between 0 and 2
    pub contrast: f32,
    /// will overlay the image/video with a color filter
    pub with_overlay: bool,
    pub overlay_mix_blend_mode: MixBlendMode,
    pub overlay_color: String,
    /// mute video backgrounds
    pub muted: bool,
    /// NAI Ambient Light — opt-in decorative lighting over the still image.
    /// Defaults to `off`/disabled so pre-existing wallpapers and fresh installs
    /// are never recolored until the user explicitly enables a preset.
    pub ambient_light: AmbientLightSettings,
}

impl Default for WallpaperInstanceSettings {
    fn default() -> Self {
        Self {
            playback_speed: PlaybackSpeed::default(),
            flip_vertical: false,
            flip_horizontal: false,
            blur: 0,
            object_fit: ObjectFit::default(),
            object_position: ObjectPosition::default(),
            saturation: 1.0,
            contrast: 1.0,
            with_overlay: false,
            overlay_mix_blend_mode: MixBlendMode::default(),
            overlay_color: "#ff0000".to_string(),
            muted: true,
            ambient_light: AmbientLightSettings::default(),
        }
    }
}

/// Ambient light cycle timing (all durations in ms). `passDurationMs` covers
/// fade-in + hold + fade-out of one illumination pass; `restDurationMs` is the
/// dormant interval that follows before the next pass.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct AmbientLightTiming {
    pub pass_duration_ms: u32,
    pub rest_duration_ms: u32,
}

impl Default for AmbientLightTiming {
    fn default() -> Self {
        // ~25s active pass + ~120s dormant (spec §2.1).
        Self {
            pass_duration_ms: 25_000,
            rest_duration_ms: 120_000,
        }
    }
}

/// A normalized (0..1) hotspot position in the original image coordinate space.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct AmbientLightHotspot {
    pub x: f32,
    pub y: f32,
}

impl Default for AmbientLightHotspot {
    fn default() -> Self {
        Self { x: 0.5, y: 0.5 }
    }
}

/// NAI Ambient Light preset. `Off` is the default (never animate); unknown
/// future presets deserialize to `Off` so the settings document never breaks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
#[serde(rename_all = "camelCase")]
pub enum AmbientLightPreset {
    #[default]
    Off,
    Subtle,
    GoldenSilk,
    Custom,
}

/// Unknown/missing preset values safely resolve to `Off` so a future preset
/// never poisons the whole settings document or panics (spec §3 contract).
impl<'de> serde::Deserialize<'de> for AmbientLightPreset {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s: Option<String> = serde::Deserialize::deserialize(deserializer).ok();
        Ok(match s.as_deref() {
            Some("subtle") => AmbientLightPreset::Subtle,
            Some("goldenSilk") => AmbientLightPreset::GoldenSilk,
            Some("custom") => AmbientLightPreset::Custom,
            _ => AmbientLightPreset::Off,
        })
    }
}

/// Per-wallpaper Ambient Light configuration. Never bundled with the installer
/// wallpaper; only applies to a locally selected still image and only after the
/// user explicitly opts in by choosing a preset.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(default, rename_all = "camelCase")]
pub struct AmbientLightSettings {
    pub enabled: bool,
    pub preset: AmbientLightPreset,
    /// Light strength, 0.02..=0.18 alpha equivalent, clamped (spec §2.1).
    pub intensity: f32,
    pub timing: AmbientLightTiming,
    /// Optional custom hotspot positions (normalized). Only used for `Custom`.
    pub hotspot1: Option<AmbientLightHotspot>,
    pub hotspot2: Option<AmbientLightHotspot>,
}

impl Default for AmbientLightSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: AmbientLightPreset::Off,
            intensity: 0.08,
            timing: AmbientLightTiming::default(),
            hotspot1: Some(AmbientLightHotspot { x: 0.60, y: 0.21 }),
            hotspot2: Some(AmbientLightHotspot { x: 0.83, y: 0.82 }),
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum ObjectFit {
    Fill,
    Contain,
    #[default]
    Cover,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum ObjectPosition {
    Top,
    #[default]
    Center,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum MixBlendMode {
    Normal,
    #[default]
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    PlusDarker,
    PlusLighter,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(repr(enum = name)))]
pub enum PlaybackSpeed {
    XDot25,
    XDot5,
    XDot75,
    #[default]
    X1,
    X1Dot25,
    X1Dot5,
    X1Dot75,
    X2,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_ambient_light_deserializes_to_disabled_defaults() {
        // Old wallpapers (prior to the ambient feature) carry no `ambientLight`
        // key. They must parse and remain disabled/default — never recolored.
        let legacy = r##"{
            "playbackSpeed": "x1",
            "flipHorizontal": false,
            "flipVertical": false,
            "blur": 0,
            "objectFit": "cover",
            "objectPosition": "center",
            "saturation": 1.0,
            "contrast": 1.0,
            "withOverlay": false,
            "overlayMixBlendMode": "normal",
            "overlayColor": "#ff0000",
            "muted": true
        }"##;
        let cfg: WallpaperInstanceSettings = serde_json::from_str(legacy).expect("legacy parses");
        assert!(!cfg.ambient_light.enabled);
        assert_eq!(cfg.ambient_light.preset, AmbientLightPreset::Off);
        assert_eq!(cfg.ambient_light.intensity, 0.08);
        assert_eq!(cfg.ambient_light.timing.pass_duration_ms, 25_000);
        assert_eq!(cfg.ambient_light.timing.rest_duration_ms, 120_000);
    }

    #[test]
    fn explicit_opt_in_round_trips() {
        let cfg = WallpaperInstanceSettings {
            ambient_light: AmbientLightSettings {
                enabled: true,
                preset: AmbientLightPreset::GoldenSilk,
                intensity: 0.12,
                timing: AmbientLightTiming {
                    pass_duration_ms: 30_000,
                    rest_duration_ms: 90_000,
                },
                hotspot1: Some(AmbientLightHotspot { x: 0.6, y: 0.21 }),
                hotspot2: Some(AmbientLightHotspot { x: 0.83, y: 0.82 }),
            },
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let back: WallpaperInstanceSettings = serde_json::from_str(&json).unwrap();
        assert!(back.ambient_light.enabled);
        assert_eq!(back.ambient_light.preset, AmbientLightPreset::GoldenSilk);
        assert_eq!(back.ambient_light.intensity, 0.12);
        assert_eq!(back.ambient_light.hotspot1.unwrap().x, 0.6);
    }

    #[test]
    fn unknown_future_preset_falls_back_to_off_without_poisoning() {
        // A future preset name must NOT panic or poison the whole document; it
        // resolves to the safe `Off` default (spec §3 settings contract).
        let json =
            r#"{"ambientLight": { "enabled": true, "preset": "neon-mega", "intensity": 0.09 }}"#;
        let cfg: WallpaperInstanceSettings =
            serde_json::from_str(json).expect("unknown preset is safe");
        assert_eq!(cfg.ambient_light.preset, AmbientLightPreset::Off);
        // remaining fields parse (document not poisoned)
        assert_eq!(cfg.ambient_light.intensity, 0.09);
        assert!(cfg.ambient_light.enabled);
    }
}
