import { InputNumber, Select, Switch } from "antd";
import { useTranslation } from "react-i18next";
import { SettingsGroup, SettingsOption, SettingsSubGroup } from "../../../../../../components/SettingsBox/index.tsx";

import { getWmConfig, setWmAnimations } from "../../application.ts";

export function WmAnimationsSettings() {
  const wmConfig = getWmConfig();
  const animations = wmConfig.animations;
  const preset = MotionPresets.find((item) =>
    item.durationMs === Number(animations.durationMs) && item.easeFunction === animations.easeFunction
  )?.value;

  const { t } = useTranslation();

  return (
    <SettingsGroup>
      <SettingsOption
        label="Motion profile (Dock + Window Manager)"
        action={
          <Select
            style={{ width: "220px" }}
            placeholder="Custom"
            value={preset}
            options={MotionPresets.map(({ value, label }) => ({ value, label }))}
            onSelect={(value) => {
              const selected = MotionPresets.find((item) => item.value === value);
              if (!selected) return;
              setWmAnimations({
                ...animations,
                enabled: true,
                durationMs: selected.durationMs,
                easeFunction: selected.easeFunction,
              });
            }}
          />
        }
      />
      <SettingsSubGroup
        label={
          <SettingsOption
            label={t("wm.animations.enable")}
            action={
              <Switch
                checked={animations.enabled}
                onChange={(value) => {
                  setWmAnimations({
                    ...animations,
                    enabled: value,
                  });
                }}
              />
            }
          />
        }
      >
        <SettingsOption
          label={t("wm.animations.duration")}
          action={
            <InputNumber
              min={16}
              max={1500}
              value={Number(animations.durationMs)}
              onChange={(value) => {
                let parsed = value ?? 100;
                setWmAnimations({
                  ...animations,
                  durationMs: parsed,
                });
              }}
            />
          }
        />
        <SettingsOption
          label={t("wm.animations.ease_function")}
          action={
            <Select
              showSearch
              options={EaseFunctions}
              value={animations.easeFunction}
              onSelect={(value) => {
                setWmAnimations({
                  ...animations,
                  easeFunction: value,
                });
              }}
              style={{ width: "150px" }}
            />
          }
        />
      </SettingsSubGroup>
    </SettingsGroup>
  );
}

const EaseFunctions = [
  "Linear",
  "EaseIn",
  "EaseOut",
  "EaseInOut",
  "EaseInQuad",
  "EaseOutQuad",
  "EaseInOutQuad",
  "EaseInCubic",
  "EaseOutCubic",
  "EaseInOutCubic",
  "EaseInQuart",
  "EaseOutQuart",
  "EaseInOutQuart",
  "EaseInQuint",
  "EaseOutQuint",
  "EaseInOutQuint",
  "EaseInExpo",
  "EaseOutExpo",
  "EaseInOutExpo",
  "EaseInCirc",
  "EaseOutCirc",
  "EaseInOutCirc",
  "EaseInBack",
  "EaseOutBack",
  "EaseInOutBack",
  "EaseInElastic",
  "EaseOutElastic",
  "EaseInOutElastic",
  "EaseInBounce",
  "EaseOutBounce",
  "EaseInOutBounce",
].map((f) => ({ value: f }));

/** Profiles reuse the existing native easing ABI and persisted WM animation
 * settings. No new renderer-only setting can drift out of sync with Rust. */
const MotionPresets = [
  { value: "hyperdrive", label: "Hyperdrive · 48 ms", durationMs: 48, easeFunction: "EaseOutCubic" },
  { value: "chrome-snap", label: "Y2K Chrome Snap · 100 ms", durationMs: 100, easeFunction: "EaseOutBack" },
  { value: "liquid-elastic", label: "Y2K Liquid Elastic · 170 ms", durationMs: 170, easeFunction: "EaseOutElastic" },
  { value: "crt-pop", label: "Y2K CRT Pop · 115 ms", durationMs: 115, easeFunction: "EaseOutBounce" },
] as const;
