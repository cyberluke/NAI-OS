import { invoke, SeelenCommand } from "@seelen-ui/lib";
import type { WidgetId } from "@seelen-ui/lib/types";
import { terminalBus } from "@nai/terminal-bus";
import { Button, Select, Slider, Switch, Tag } from "antd";
import { useEffect, useState } from "react";

import cs from "./index.module.css";
import lcs from "./LusiVoicePePanel.module.css";

interface LedEffectOption {
  id: string;
  label: string;
  description: string;
  swatch: string;
  defaultColor: string;
}

interface DialModeOption {
  id: string;
  label: string;
  shortLabel: string;
  unit: string;
  min: number;
  max: number;
  step: number;
  defaultValue: number;
  description: string;
}

interface DspPresetOption {
  id: string;
  label: string;
  description: string;
  wet: number;
  eqAmount: number;
  sideAirDb: number;
  makeup: number;
  speed: number;
  stereo: boolean;
  limiter: boolean;
}

const LED_EFFECTS: readonly LedEffectOption[] = [
  { id: "off", label: "Off", description: "Power down all 12 ring LEDs.", swatch: "linear-gradient(135deg, #171920, #232630)", defaultColor: "#000000" },
  { id: "solid", label: "Solid", description: "Static custom RGB ring color.", swatch: "linear-gradient(135deg, #dfc58c, #b59657)", defaultColor: "#dfc58c" },
  { id: "idle", label: "Idle", description: "Warm Solaris Champagne standby halo.", swatch: "radial-gradient(circle, #dfc58c 0%, #2b2d36 80%)", defaultColor: "#dfc58c" },
  { id: "listening", label: "Listening", description: "Turquoise directional STT beam.", swatch: "conic-gradient(from 0deg, #5ac6b0, #1e3d3a, #5ac6b0)", defaultColor: "#5ac6b0" },
  { id: "thinking", label: "Thinking", description: "Orbiting gold comet during inference.", swatch: "conic-gradient(from 90deg, #f0c93a, #24262f 45%, #dfc58c)", defaultColor: "#f0c93a" },
  { id: "speaking", label: "Speaking", description: "Speech-envelope modulated gold ring.", swatch: "radial-gradient(circle, #f0c93a 15%, #dfc58c 55%, #3c3320 100%)", defaultColor: "#f0c93a" },
  { id: "breathing", label: "Breathing", description: "Smooth sinusoidal luminance breath.", swatch: "radial-gradient(circle, #dfc58c 0%, #5c4f35 60%, #1c1e24 100%)", defaultColor: "#dfc58c" },
  { id: "pulse", label: "Pulse", description: "Rhythmic amber heartbeat pulse.", swatch: "linear-gradient(135deg, #f0c93a, #ff8f4d)", defaultColor: "#ff9f43" },
  { id: "rainbow", label: "Rainbow", description: "Rotating 360-degree prism wave.", swatch: "conic-gradient(#ff5f6d, #ffc371, #56f5c2, #4debff, #8d7cff, #ff5f6d)", defaultColor: "#4debff" },
  { id: "aurora", label: "Aurora", description: "Emerald, cyan & violet drift.", swatch: "linear-gradient(135deg, #2ee59d, #38bdf8, #8b5cf6)", defaultColor: "#2ee59d" },
  { id: "ocean", label: "Ocean", description: "Deep sapphire and seafoam tide.", swatch: "linear-gradient(135deg, #0ea5e9, #1d4ed8, #5ac6b0)", defaultColor: "#0ea5e9" },
  { id: "ember", label: "Ember", description: "Crackling hearth amber & crimson.", swatch: "linear-gradient(135deg, #ff512f, #f09819, #8a2314)", defaultColor: "#ff6b35" },
  { id: "cyberpunk", label: "Cyberpunk", description: "Magenta & electric cyan neon.", swatch: "linear-gradient(135deg, #ff2e93, #7c3aed, #00f0ff)", defaultColor: "#00f0ff" },
  { id: "alert", label: "Alert", description: "High-visibility amber/red attention.", swatch: "linear-gradient(135deg, #ef4444, #f59e0b)", defaultColor: "#ef4444" },
];

const DIAL_MODES: readonly DialModeOption[] = [
  { id: "volume", label: "Master Volume", shortLabel: "VOL", unit: "%", min: 0, max: 100, step: 2, defaultValue: 72, description: "Speaker & line-out playout level." },
  { id: "dsp_wet", label: "EMT-140 Plate Wet", shortLabel: "WET", unit: "%", min: 0, max: 100, step: 5, defaultValue: 18, description: "EMT-140 reverb wet/dry mix." },
  { id: "dsp_eq", label: "Broadcast Presence EQ", shortLabel: "EQ", unit: "%", min: 0, max: 100, step: 5, defaultValue: 45, description: "Radio Vocal Pro warmth & presence." },
  { id: "dsp_air", label: "Side Air Shelf", shortLabel: "AIR", unit: "dB", min: -6, max: 12, step: 0.5, defaultValue: 3.0, description: "Upper harmonic sheen (>10 kHz)." },
  { id: "tts_speed", label: "TTS Speech Tempo", shortLabel: "SPD", unit: "x", min: 0.5, max: 2.0, step: 0.05, defaultValue: 1.0, description: "Real-time speech & karaoke speed." },
  { id: "led_brightness", label: "LED Ring Brightness", shortLabel: "LED", unit: "%", min: 0, max: 100, step: 5, defaultValue: 65, description: "12-LED ring & strip luminance." },
];

const DSP_PRESETS: readonly DspPresetOption[] = [
  { id: "host_passthrough", label: "As Sent (Host)", description: "Forward incoming host DSP & speed settings as-is", wet: 0.14, eqAmount: 0.35, sideAirDb: 2.0, makeup: 1.05, speed: 1.0, stereo: true, limiter: true },
  { id: "studio_clean", label: "Studio Clean", description: "Neutral reference with light EMT-140 glue", wet: 0.14, eqAmount: 0.35, sideAirDb: 2.0, makeup: 1.05, speed: 1.0, stereo: true, limiter: true },
  { id: "fm_broadcast", label: "FM Broadcast", description: "Rich broadcast presence & crisp air", wet: 0.22, eqAmount: 0.72, sideAirDb: 4.5, makeup: 1.35, speed: 1.02, stereo: true, limiter: true },
  { id: "dry_intimate", label: "Dry Intimate", description: "Close-mic dry vocal, minimal plate", wet: 0.04, eqAmount: 0.25, sideAirDb: 1.0, makeup: 1.0, speed: 0.98, stereo: false, limiter: true },
  { id: "late_night_lounge", label: "Late Night Lounge", description: "Velvet stereo tail & relaxed cadence", wet: 0.38, eqAmount: 0.42, sideAirDb: -1.5, makeup: 0.95, speed: 0.92, stereo: true, limiter: true },
  { id: "fast_briefing", label: "Fast Briefing", description: "Crisp 1.25x executive pace", wet: 0.08, eqAmount: 0.58, sideAirDb: 3.5, makeup: 1.2, speed: 1.25, stereo: true, limiter: true },
];

const GESTURE_OPTIONS = [
  { key: "single_press", label: "Single Press (1x Tap)" },
  { key: "double_press", label: "Double Press (2x Tap)" },
  { key: "triple_press", label: "Triple Press (3x Tap)" },
  { key: "long_press", label: "Long Press (Hold)" },
  { key: "easter_egg_press", label: "Morse / Secret Press" },
] as const;

const BINDING_CHOICES = [
  { value: "ptt_toggle", label: "Toggle Push-to-Talk / Dictation" },
  { value: "interrupt_tts", label: "Interrupt TTS (Barge-In)" },
  { value: "cycle_dial_mode", label: "Cycle Rotary Dial Mode" },
  { value: "cycle_studio_preset", label: "Cycle Studio DSP Preset" },
  { value: "cycle_led_effect", label: "Cycle LED Ring Preset" },
  { value: "toggle_dnd", label: "Toggle Do Not Disturb" },
  { value: "open_control_deck", label: "Open LUSI Control Deck" },
  { value: "run_default_combo", label: "Run Default COMBO" },
];

const rawInvoke = <T = unknown>(command: string, args?: Record<string, unknown>): Promise<T> =>
  terminalBus.invoke<T>(command as never, args);

function formatDialValue(mode: DialModeOption, val: number): string {
  if (mode.id === "tts_speed") return `${val.toFixed(2)}x`;
  if (mode.id === "dsp_air") return `${val >= 0 ? "+" : ""}${val.toFixed(1)} dB`;
  return `${Math.round(val)}${mode.unit}`;
}

export function LusiVoicePePanel() {
  const [effect, setEffect] = useState("idle");
  const [color, setColor] = useState("#dfc58c");
  const [brightness, setBrightness] = useState(65);
  const [speed, setSpeed] = useState(0.85);
  const [autoSyncSpeech, setAutoSyncSpeech] = useState(true);

  const [activeDialMode, setActiveDialMode] = useState("volume");
  const [dialValues, setDialValues] = useState<Record<string, number>>({
    volume: 72,
    dsp_wet: 18,
    dsp_eq: 45,
    dsp_air: 3.0,
    tts_speed: 1.0,
    led_brightness: 65,
  });
  const [dnd, setDnd] = useState(false);
  const [buttonBindings, setButtonBindings] = useState<Record<string, string>>({
    single_press: "ptt_toggle",
    double_press: "cycle_dial_mode",
    triple_press: "cycle_studio_preset",
    long_press: "toggle_dnd",
    easter_egg_press: "cycle_led_effect",
  });

  const [dspPreset, setDspPreset] = useState("studio_clean");
  const [wet, setWet] = useState(0.14);
  const [eqAmount, setEqAmount] = useState(0.35);
  const [sideAirDb, setSideAirDb] = useState(2.0);
  const [makeup, setMakeup] = useState(1.05);
  const [ttsSpeed, setTtsSpeed] = useState(1.0);
  const [stereo, setStereo] = useState(true);
  const [limiter, setLimiter] = useState(true);

  const [connected, setConnected] = useState(false);
  const [aecState, setAecState] = useState("idle");
  const [erleDb, setErleDb] = useState<number | null>(null);
  const [selectedChannel, setSelectedChannel] = useState("auto");
  const [notice, setNotice] = useState<string | null>(null);

  async function hydrate() {
    const [modesRes, ledRes, dspRes, diagRes] = await Promise.allSettled([
      rawInvoke<Record<string, unknown>>("nai_voice_pe_modes_get"),
      rawInvoke<Record<string, unknown>>("nai_voice_pe_led_effects"),
      rawInvoke<Record<string, unknown>>("nai_tts_dsp_get"),
      rawInvoke<Record<string, unknown>>("nai_voice_pe_diagnostics"),
    ]);

    if (ledRes.status === "fulfilled" && ledRes.value) {
      const cur = (ledRes.value.led as Record<string, unknown> | undefined) ?? (ledRes.value.current as Record<string, unknown> | undefined) ?? ledRes.value;
      const eff = cur.resting_effect ?? cur.restingEffect ?? cur.active_effect ?? cur.activeEffect ?? cur.effect;
      if (typeof eff === "string") setEffect(eff);
      const gaugeLocked = Boolean(cur.dial_gauge_active ?? cur.dialGaugeActive);
      const speechOverride = Boolean(cur.speech_override_active ?? cur.isSpeakingOverride);
      if (!gaugeLocked && !speechOverride) {
        if (typeof cur.color === "string") setColor(cur.color);
        else if (Array.isArray(cur.rgb) && cur.rgb.length >= 3) {
          const rgbArr = cur.rgb as unknown[];
          const r = Number(rgbArr[0]);
          const g = Number(rgbArr[1]);
          const b = Number(rgbArr[2]);
          const scale = r <= 1 && g <= 1 && b <= 1 ? 255 : 1;
          const toHex = (n: number) => Math.max(0, Math.min(255, Math.round(n * scale))).toString(16).padStart(2, "0");
          setColor(`#${toHex(r)}${toHex(g)}${toHex(b)}`);
        }
      }
      if (typeof cur.brightness === "number") {
        setBrightness(Math.round(cur.brightness <= 1 ? cur.brightness * 100 : cur.brightness));
      }
      const spd = cur.speed_hz ?? cur.speed;
      if (typeof spd === "number") setSpeed(spd);
      const sync = cur.auto_sync ?? cur.autoSyncSpeech;
      if (typeof sync === "boolean") setAutoSyncSpeech(sync);
    }

    if (modesRes.status === "fulfilled" && modesRes.value) {
      const m = modesRes.value;
      const modeVal = m.activeMode ?? m.activeDialMode;
      if (typeof modeVal === "string") setActiveDialMode(modeVal);
      if (m.dialValues && typeof m.dialValues === "object") {
        setDialValues((prev) => ({ ...prev, ...(m.dialValues as Record<string, number>) }));
      }
      const dndVal = m.dndSpeechMuted ?? m.dnd;
      if (typeof dndVal === "boolean") setDnd(dndVal);
      if (m.buttonBindings && typeof m.buttonBindings === "object") {
        setButtonBindings((prev) => ({ ...prev, ...(m.buttonBindings as Record<string, string>) }));
      }
    }

    if (dspRes.status === "fulfilled" && dspRes.value) {
      const d = (dspRes.value.dsp as Record<string, unknown> | undefined) ?? dspRes.value;
      if (typeof d.preset === "string") setDspPreset(d.preset);
      if (typeof d.wet === "number") setWet(d.wet);
      const eq = d.eqAmount ?? d.eq_amount;
      if (typeof eq === "number") setEqAmount(eq);
      const air = d.sideAirDb ?? d.side_air_db;
      if (typeof air === "number") setSideAirDb(air);
      if (typeof d.makeup === "number") setMakeup(d.makeup);
      if (typeof d.speed === "number") setTtsSpeed(d.speed);
      if (typeof d.stereo === "boolean") setStereo(d.stereo);
      if (typeof d.limiter === "boolean") setLimiter(d.limiter);
    }

    if (diagRes.status === "fulfilled" && diagRes.value) {
      const g = diagRes.value;
      if (typeof g.connected === "boolean") setConnected(g.connected);
      if (typeof g.aecState === "string") setAecState(g.aecState);
      if (typeof g.erleDb === "number") setErleDb(g.erleDb);
      if (typeof g.selectedChannel === "string") setSelectedChannel(g.selectedChannel);
    }
  }

  useEffect(() => {
    void hydrate();
    let disposed = false;
    let unsub: (() => void) | undefined;
    void terminalBus
      .subscribe<Record<string, unknown>>("nai::lusi-widgets-event" as never, ({ payload }) => {
        if (disposed || !payload || typeof payload !== "object") return;
        const type = typeof payload.type === "string" ? payload.type : "";
        const data = (payload.payload && typeof payload.payload === "object"
          ? payload.payload
          : payload) as Record<string, unknown>;
        if (type === "voice_pe.led_effect_cycled" || type === "voice_pe.led_changed") {
          if (typeof data.effect === "string") setEffect(data.effect);
          if (typeof data.color === "string") setColor(data.color);
          if (typeof data.brightness === "number") setBrightness(data.brightness);
        } else if (type === "voice_pe.mode_changed" && typeof data.activeDialMode === "string") {
          setActiveDialMode(data.activeDialMode);
        } else if (type === "voice_pe.dnd_changed" && typeof data.dnd === "boolean") {
          setDnd(data.dnd);
        } else if (type === "voice_pe.preset_applied" || type === "tts.dsp.changed") {
          if (typeof data.preset === "string") setDspPreset(data.preset);
          if (typeof data.wet === "number") setWet(data.wet);
          if (typeof data.eqAmount === "number") setEqAmount(data.eqAmount);
          if (typeof data.sideAirDb === "number") setSideAirDb(data.sideAirDb);
          if (typeof data.speed === "number") setTtsSpeed(data.speed);
        }
      })
      .then((u) => {
        unsub = u;
        if (disposed) u();
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unsub?.();
    };
  }, []);

  async function applyLed(
    patch: Partial<{
      effect: string;
      color: string;
      brightness: number;
      speed: number;
      autoSyncSpeech: boolean;
    }>,
    testFlash = false,
  ) {
    const next = {
      effect: patch.effect ?? effect,
      color: patch.color ?? color,
      brightness: patch.brightness ?? brightness,
      speed: patch.speed ?? speed,
      autoSyncSpeech: patch.autoSyncSpeech ?? autoSyncSpeech,
      testFlash,
    };
    setEffect(next.effect);
    setColor(next.color);
    setBrightness(next.brightness);
    setSpeed(next.speed);
    setAutoSyncSpeech(next.autoSyncSpeech);
    try {
      const cleanHex = next.color.replace(/^#/, "");
      const rgb = /^[0-9a-fA-F]{6}$/.test(cleanHex)
        ? [
            Number((parseInt(cleanHex.slice(0, 2), 16) / 255).toFixed(3)),
            Number((parseInt(cleanHex.slice(2, 4), 16) / 255).toFixed(3)),
            Number((parseInt(cleanHex.slice(4, 6), 16) / 255).toFixed(3)),
          ]
        : [0.87, 0.77, 0.55];
      const sendRgb =
        next.effect === "solid" ||
        (patch.color !== undefined && (next.effect === "breathing" || next.effect === "pulse"));
      if (patch.effect !== undefined && activeDialMode !== "volume") {
        await rawInvoke("nai_voice_pe_modes_set", { mode: "volume" }).catch(() => {});
        setActiveDialMode("volume");
      }
      await rawInvoke("nai_voice_pe_led_set", {
        effect: next.effect,
        ...(sendRgb ? { rgb } : {}),
        brightness: Number((next.brightness / 100).toFixed(3)),
        speed_hz: next.speed,
        auto_sync: next.autoSyncSpeech,
        ...(testFlash ? { flash_ms: 450 } : {}),
      });
      setNotice(testFlash ? `Test flash sent (${next.effect})` : `LED preset set to ${next.effect}`);
    } catch (e) {
      setNotice(`LED update failed: ${String(e)}`);
    }
  }

  async function selectDialMode(modeId: string) {
    setActiveDialMode(modeId);
    try {
      await rawInvoke("nai_voice_pe_modes_set", { mode: modeId });
      setNotice(`Rotary dial mode set to ${modeId}`);
    } catch (e) {
      setNotice(`Dial mode update failed: ${String(e)}`);
    }
  }

  async function updateDialValue(modeId: string, val: number) {
    const next = { ...dialValues, [modeId]: val };
    setDialValues(next);
    try {
      if (modeId === "dsp_wet") await applyDsp({ wet: val / 100 });
      else if (modeId === "dsp_eq") await applyDsp({ eqAmount: val / 100 });
      else if (modeId === "dsp_air") await applyDsp({ sideAirDb: val });
      else if (modeId === "tts_speed") await applyDsp({ speed: val });
      else if (modeId === "led_brightness") await applyLed({ brightness: val });
    } catch {
      // non-fatal during continuous drag
    }
  }

  async function toggleDnd(nextDnd: boolean) {
    setDnd(nextDnd);
    try {
      await rawInvoke("nai_voice_pe_modes_set", { dndSpeechMuted: nextDnd });
    } catch (e) {
      setNotice(`DND update failed: ${String(e)}`);
    }
  }

  async function updateBinding(gesture: string, action: string) {
    const next = { ...buttonBindings, [gesture]: action };
    setButtonBindings(next);
    try {
      await rawInvoke("nai_voice_pe_modes_set", { buttonBindings: next });
      setNotice(`Updated ${gesture} -> ${action}`);
    } catch (e) {
      setNotice(`Binding update failed: ${String(e)}`);
    }
  }

  async function applyDsp(patch: Partial<DspPresetOption & { preset: string }>) {
    const next = {
      preset: patch.preset ?? dspPreset,
      wet: patch.wet ?? wet,
      eqAmount: patch.eqAmount ?? eqAmount,
      sideAirDb: patch.sideAirDb ?? sideAirDb,
      makeup: patch.makeup ?? makeup,
      speed: patch.speed ?? ttsSpeed,
      stereo: patch.stereo ?? stereo,
      limiter: patch.limiter ?? limiter,
    };
    setDspPreset(next.preset);
    setWet(next.wet);
    setEqAmount(next.eqAmount);
    setSideAirDb(next.sideAirDb);
    setMakeup(next.makeup);
    setTtsSpeed(next.speed);
    setStereo(next.stereo);
    setLimiter(next.limiter);
    try {
      const isPassthrough = next.preset === "host_passthrough";
      await rawInvoke("nai_tts_dsp_set", {
        enabled: true,
        preset: next.preset,
        passthrough: isPassthrough,
        forcePreset: !isPassthrough,
        stereo: next.stereo,
        wet: next.wet,
        makeup: next.makeup,
        side_air_db: next.sideAirDb,
        eq_amount: next.eqAmount,
        limiter: next.limiter,
        ...(!isPassthrough ? { speed: next.speed } : {}),
      });
      if (patch.speed !== undefined || !isPassthrough) {
        await rawInvoke("nai_voice_pe_modes_set", {
          ...(isPassthrough ? {} : { preset: next.preset, forcePreset: true }),
          speedOverride: isPassthrough ? null : next.speed,
        });
      }
      setNotice(
        isPassthrough
          ? "Forwarding incoming host DSP settings as-is"
          : `Radio Vocal Pro DSP forced (${next.preset})`,
      );
    } catch (e) {
      setNotice(`DSP update failed: ${String(e)}`);
    }
  }

  function openLiveHud(tab: "led" | "voice_pe" | "combos" = "led") {
    void invoke(SeelenCommand.TriggerWidget, {
      payload: {
        id: "@seelen/lusi-widgets" as WidgetId,
        customArgs: { action: "open", tab },
      },
    }).catch((e) => setNotice(`Failed to open Live HUD: ${String(e)}`));
  }

  const activeDialMeta = DIAL_MODES.find((m) => m.id === activeDialMode) ?? DIAL_MODES[0]!;
  const activeDialVal = dialValues[activeDialMeta.id] ?? activeDialMeta.defaultValue;

  return (
    <section className={lcs.panel} aria-label="Voice PE LED Strip and Audio Studio">
      <div className={lcs.header}>
        <div>
          <h2>Voice PE LED Strip &amp; Radio Vocal Pro Studio</h2>
          <p className={cs.meta}>
            Configure the 14 LED ring presets, 6 rotary dial modes, EMT-140 Vocal Pro DSP, and Live HUD overlay.
          </p>
        </div>
        <div className={lcs.headerActions}>
          <Tag color={connected ? "green" : "default"}>
            {connected ? "Voice PE Linked" : "Standby"}
          </Tag>
          <Button size="small" type="primary" onClick={() => openLiveHud("voice_pe")}>
            Open Audio Console
          </Button>
          <Button size="small" onClick={() => void hydrate()}>
            Refresh
          </Button>
        </div>
      </div>

      <div className={lcs.diagRow}>
        <Tag>AEC: {aecState}</Tag>
        <Tag>ERLE: {erleDb != null ? `${erleDb.toFixed(1)} dB` : "—"}</Tag>
        <Tag>Channel: {selectedChannel}</Tag>
        <span style={{ marginLeft: "auto", display: "inline-flex", alignItems: "center", gap: 8 }}>
          <span className={cs.meta}>Do Not Disturb</span>
          <Switch size="small" checked={dnd} onChange={(v) => void toggleDnd(v)} />
        </span>
      </div>

      <div className={lcs.subSection}>
        <div className={lcs.subHead}>
          <h3>LED Strip &amp; 12-LED Ring (14 Presets)</h3>
          <Button size="small" onClick={() => void applyLed({}, true)}>
            Test Flash
          </Button>
        </div>
        <div className={lcs.swatchGrid}>
          {LED_EFFECTS.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`${lcs.swatchCard} ${effect === item.id ? lcs.swatchCardSelected : ""}`}
              title={item.description}
              onClick={() => void applyLed({ effect: item.id })}
            >
              <span className={lcs.swatchOrb} style={{ background: item.swatch }} />
              <span className={lcs.swatchLabel}>{item.label}</span>
            </button>
          ))}
        </div>

        <div className={lcs.colorRow}>
          <span className={cs.meta}>Custom RGB:</span>
          <input
            type="color"
            className={lcs.colorInput}
            value={color}
            onChange={(e) => {
              const nextEff = effect === "breathing" || effect === "pulse" ? effect : "solid";
              void applyLed({ effect: nextEff, color: e.currentTarget.value });
            }}
          />
          <code>{color.toUpperCase()}</code>
          <span style={{ marginLeft: "auto", display: "inline-flex", alignItems: "center", gap: 8 }}>
            <span className={cs.meta}>Auto-Sync Speech</span>
            <Switch
              size="small"
              checked={autoSyncSpeech}
              onChange={(v) => void applyLed({ autoSyncSpeech: v })}
            />
          </span>
        </div>

        <div className={lcs.sliderRow}>
          <span>Brightness</span>
          <Slider
            min={0}
            max={100}
            step={1}
            value={brightness}
            onChange={(v) => void applyLed({ brightness: v })}
          />
          <span className={lcs.sliderValue}>{Math.round(brightness)}%</span>
        </div>

        <div className={lcs.sliderRow}>
          <span>Animation Speed</span>
          <Slider
            min={0.05}
            max={4.0}
            step={0.05}
            value={speed}
            onChange={(v) => void applyLed({ speed: v })}
          />
          <span className={lcs.sliderValue}>{speed.toFixed(2)} Hz</span>
        </div>
      </div>

      <div className={lcs.subSection}>
        <div className={lcs.subHead}>
          <h3>Rotary Dial Modes (6 Modes)</h3>
          <span className={cs.meta}>
            Active: <b>{activeDialMeta.label}</b> ({formatDialValue(activeDialMeta, activeDialVal)})
          </span>
        </div>
        <div className={lcs.dialGrid}>
          {DIAL_MODES.map((dm) => {
            const v = dialValues[dm.id] ?? dm.defaultValue;
            return (
              <button
                key={dm.id}
                type="button"
                className={`${lcs.dialBtn} ${activeDialMode === dm.id ? lcs.dialBtnActive : ""}`}
                title={dm.description}
                onClick={() => void selectDialMode(dm.id)}
              >
                <strong>{dm.shortLabel} · {formatDialValue(dm, v)}</strong>
                <span>{dm.label}</span>
              </button>
            );
          })}
        </div>

        <div className={lcs.sliderRow}>
          <span>{activeDialMeta.label}</span>
          <Slider
            min={activeDialMeta.min}
            max={activeDialMeta.max}
            step={activeDialMeta.step}
            value={activeDialVal}
            onChange={(v) => void updateDialValue(activeDialMeta.id, v)}
          />
          <span className={lcs.sliderValue}>{formatDialValue(activeDialMeta, activeDialVal)}</span>
        </div>
      </div>

      <div className={lcs.subSection}>
        <div className={lcs.subHead}>
          <h3>Radio Vocal Pro &amp; EMT-140 Studio Presets</h3>
          <Button size="small" onClick={() => openLiveHud("voice_pe")}>
            Open Full Audio Deck
          </Button>
        </div>

        <div className={lcs.presetGrid}>
          {DSP_PRESETS.map((p) => (
            <button
              key={p.id}
              type="button"
              className={`${lcs.dialBtn} ${dspPreset === p.id ? lcs.dialBtnActive : ""}`}
              onClick={() =>
                void applyDsp({
                  preset: p.id,
                  wet: p.wet,
                  eqAmount: p.eqAmount,
                  sideAirDb: p.sideAirDb,
                  makeup: p.makeup,
                  speed: p.speed,
                  stereo: p.stereo,
                  limiter: p.limiter,
                })}
            >
              <strong>{p.label}</strong>
              <span>{p.description}</span>
            </button>
          ))}
        </div>

        <div className={lcs.sliderRow}>
          <span>EMT-140 Plate Wet</span>
          <Slider min={0} max={1} step={0.02} value={wet} onChange={(v) => void applyDsp({ wet: v })} />
          <span className={lcs.sliderValue}>{Math.round(wet * 100)}%</span>
        </div>

        <div className={lcs.sliderRow}>
          <span>Broadcast EQ</span>
          <Slider min={0} max={1} step={0.02} value={eqAmount} onChange={(v) => void applyDsp({ eqAmount: v })} />
          <span className={lcs.sliderValue}>{Math.round(eqAmount * 100)}%</span>
        </div>

        <div className={lcs.sliderRow}>
          <span>Side Air Shelf</span>
          <Slider min={-6} max={12} step={0.5} value={sideAirDb} onChange={(v) => void applyDsp({ sideAirDb: v })} />
          <span className={lcs.sliderValue}>{sideAirDb >= 0 ? "+" : ""}{sideAirDb.toFixed(1)} dB</span>
        </div>

        <div className={lcs.sliderRow}>
          <span>TTS Speed</span>
          <Slider min={0.5} max={2.0} step={0.05} value={ttsSpeed} onChange={(v) => void applyDsp({ speed: v })} />
          <span className={lcs.sliderValue}>{ttsSpeed.toFixed(2)}x</span>
        </div>

        <div className={cs.rows}>
          {GESTURE_OPTIONS.map((g) => (
            <div key={g.key} className={cs.row}>
              <span>{g.label}</span>
              <Select
                size="small"
                style={{ width: 240 }}
                value={buttonBindings[g.key] ?? "ptt_toggle"}
                options={BINDING_CHOICES}
                onChange={(v) => void updateBinding(g.key, String(v))}
              />
            </div>
          ))}
        </div>
      </div>

      {notice && <p className={cs.meta}>{notice}</p>}
    </section>
  );
}
