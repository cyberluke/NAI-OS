import {
  type PredictiveDockModelStatus,
  type PredictiveDockTrainingEnvironment,
  terminalBus,
  TerminalCommand,
} from "@nai/terminal-bus";
import type { PredictiveDockProfile } from "@seelen-ui/lib/types";
import { BrowserTabGranularity, PredictiveDockShadowModel } from "@seelen-ui/lib/types";
import { Button, Input, InputNumber, message, Modal, Select, Switch, Tooltip } from "antd";
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { SettingsGroup, SettingsOption, SettingsSubGroup } from "../../../../components/SettingsBox/index.tsx";
import { getWegConfig, patchWegConfig } from "./application.ts";

type AnySettings = Record<string, any>;

const BUILTIN_IDS = new Set(["conservative", "balanced", "aggressive", "developer", "research"]);

function profileDefaults(profiles: PredictiveDockProfile[]): PredictiveDockProfile | null {
  return profiles.find((profile) => profile.id === "balanced") ?? profiles[0] ?? null;
}

function toNumber(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

export const PredictiveDockSection = ({ settings }: { settings: AnySettings }) => {
  const { t } = useTranslation();
  const predictiveDock: AnySettings = settings.predictiveDock ?? {};
  const profiles: PredictiveDockProfile[] = predictiveDock.profiles ?? [];
  const activeProfileId: string = predictiveDock.activeProfile ?? "balanced";
  const activeProfile = profiles.find((profile) => profile.id === activeProfileId) ?? null;

  const [modelStatus, setModelStatus] = useState<PredictiveDockModelStatus | null>(null);
  const [trainingEnv, setTrainingEnv] = useState<PredictiveDockTrainingEnvironment | null>(null);
  const [selectedModel, setSelectedModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [editorOpen, setEditorOpen] = useState(false);
  const [editor, setEditor] = useState<PredictiveDockProfile | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importText, setImportText] = useState("");
  const [exportText, setExportText] = useState("");

  const enabled = predictiveDock.enabled ?? true;

  const toCamel = (key: string) => key.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
  const patch = (value: Partial<AnySettings>) => {
    const merged: AnySettings = {};
    for (const [key, val] of Object.entries(predictiveDock)) {
      const camel = toCamel(key);
      if (!(camel in merged)) merged[camel] = val;
    }
    for (const [key, val] of Object.entries(value)) {
      merged[toCamel(key)] = val;
    }
    patchWegConfig({ predictiveDock: merged } as any);
  };

  const patchProfiles = (nextProfiles: PredictiveDockProfile[], nextActive?: string) => {
    patch({ profiles: nextProfiles, activeProfile: nextActive ?? activeProfileId });
  };

  const applyProfileLocally = (profile: PredictiveDockProfile) => {
    patch({
      activeProfile: profile.id,
      windowLevel: profile.windowLevel,
      browserTabGranularity: profile.browserTabGranularity,
      browserTitleChangeFeatures: profile.browserTitleChangeFeatures,
      pointerFeatures: profile.pointerFeatures,
      keyboardRateFeatures: profile.keyboardRateFeatures,
      clipboardChangeFeature: profile.clipboardChangeFeature,
      minTransitionsForVisuals: profile.minTransitionsForVisuals,
      strengthBandBreath: profile.strengthBandBreath,
      strengthBandHalo: profile.strengthBandHalo,
      strengthBandStrong: profile.strengthBandStrong,
      strengthBandPulse: profile.strengthBandPulse,
      activationThreshold: profile.activationThreshold,
      deactivationThreshold: profile.deactivationThreshold,
      predictionHorizonMs: profile.predictionHorizonMs,
      automaticFocusEnabled: profile.automaticFocus,
      multiHopEnabled: profile.multiHopEnabled,
      multiHopHops: profile.multiHopHops,
      multiHopEta: profile.multiHopEta,
      shadowModelEnabled: profile.shadowModelEnabled,
      shadowModel: profile.shadowModel,
    });
  };

  const refreshModel = async () => {
    try {
      const status = await terminalBus.invoke(TerminalCommand.GetPredictiveDockModelStatus);
      setModelStatus(status);
      if (!selectedModel && status.activeId) setSelectedModel(status.activeId);
    } catch (error) {
      console.warn("predictive dock model status failed", error);
    }
  };

  useEffect(() => {
    void refreshModel();
    void (async () => {
      try {
        setTrainingEnv(await terminalBus.invoke(TerminalCommand.GetPredictiveDockTrainingEnvironment));
      } catch (error) {
        setTrainingEnv({ available: false, reason: String(error) });
      }
    })();
    const timer = setInterval(() => void refreshModel(), 5000);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const withBusy = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } catch (error) {
      message.error(String(error));
    } finally {
      setBusy(false);
    }
  };

  const applyProfile = async (id: string) => {
    const profile = profiles.find((item) => item.id === id);
    if (profile) applyProfileLocally(profile);
    try {
      const next = await terminalBus.invoke<PredictiveDockProfile[]>(
        TerminalCommand.ApplyPredictiveDockProfile,
        { id },
      );
      patchProfiles(next, id);
      message.success(t("weg.predictiveDock.profile_applied"));
    } catch (error) {
      message.error(String(error));
      void refreshModel();
    }
  };

  const duplicateProfile = async () => {
    const source = activeProfileId;
    await withBusy(async () => {
      const next = await terminalBus.invoke<PredictiveDockProfile[]>(
        TerminalCommand.DuplicatePredictiveDockProfile,
        {
          id: source,
          name: "",
        },
      );
      patchProfiles(next);
      message.success(t("weg.predictiveDock.profile_duplicated"));
    });
  };

  const deleteProfile = () => {
    if (!activeProfile || activeProfile.builtin || BUILTIN_IDS.has(activeProfile.id)) return;
    Modal.confirm({
      title: t("weg.predictiveDock.profile_delete_confirm"),
      okText: t("weg.predictiveDock.profile_delete"),
      cancelText: t("weg.predictiveDock.profile_cancel"),
      onOk: () =>
        withBusy(async () => {
          const next = await terminalBus.invoke<PredictiveDockProfile[]>(
            TerminalCommand.DeletePredictiveDockProfile,
            {
              id: activeProfile.id,
            },
          );
          patchProfiles(next);
        }),
    });
  };

  const openEditor = () => {
    if (!activeProfile) return;
    setEditor({ ...activeProfile, builtin: false });
    setEditorOpen(true);
  };

  const saveEditor = async () => {
    if (!editor) return;
    await withBusy(async () => {
      const next = await terminalBus.invoke<PredictiveDockProfile[]>(
        TerminalCommand.SavePredictiveDockProfile,
        { profile: editor },
      );
      patchProfiles(next, editor.id || activeProfileId);
      setEditorOpen(false);
      message.success(t("weg.predictiveDock.profile_saved"));
    });
  };

  const exportProfiles = async () => {
    await withBusy(async () => {
      const json = await terminalBus.invoke<string>(TerminalCommand.ExportPredictiveDockProfiles);
      setExportText(json);
    });
  };

  const importProfiles = async () => {
    await withBusy(async () => {
      const next = await terminalBus.invoke<PredictiveDockProfile[]>(
        TerminalCommand.ImportPredictiveDockProfiles,
        { json: importText },
      );
      patchProfiles(next);
      setImportOpen(false);
      setImportText("");
      message.success(t("weg.predictiveDock.profile_imported"));
    });
  };

  const resetProfiles = () => {
    Modal.confirm({
      title: t("weg.predictiveDock.profile_reset_confirm"),
      okText: t("weg.predictiveDock.profile_reset"),
      cancelText: t("weg.predictiveDock.profile_cancel"),
      onOk: () =>
        withBusy(async () => {
          const next = await terminalBus.invoke<PredictiveDockProfile[]>(
            TerminalCommand.ResetPredictiveDockProfiles,
          );
          patchProfiles(next, "balanced");
          message.success(t("weg.predictiveDock.profile_reset_done"));
        }),
    });
  };

  const trainModel = async () => {
    await withBusy(async () => {
      const status = await terminalBus.invoke(TerminalCommand.TrainPredictiveDockModel);
      if (modelStatus) setModelStatus({ ...modelStatus, training: status });
      await refreshModel();
      message.info(t("weg.predictiveDock.model_training_started"));
    });
  };

  const promoteModel = async () => {
    if (!selectedModel) return;
    await withBusy(async () => {
      setModelStatus(
        await terminalBus.invoke(TerminalCommand.PromotePredictiveDockModel, { modelId: selectedModel }),
      );
      message.success(t("weg.predictiveDock.model_promoted"));
    });
  };

  const rollbackModel = async () => {
    await withBusy(async () => {
      setModelStatus(await terminalBus.invoke(TerminalCommand.RollbackPredictiveDockModel));
      message.success(t("weg.predictiveDock.model_rolled_back"));
    });
  };

  const toggle = (
    key: string,
    defaultValue: boolean,
    opts: { requiresEnabled?: boolean; requiresWindowLevel?: boolean } = {},
  ) => {
    const requiresEnabled = opts.requiresEnabled ?? true;
    const requiresWindowLevel = opts.requiresWindowLevel ?? false;
    const i18nKey = `weg.predictiveDock.${key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)}`;
    const disabled = (requiresEnabled && !enabled) || (requiresWindowLevel && !predictiveDock.windowLevel);
    const value = Boolean(predictiveDock[key] ?? defaultValue);
    return (
      <SettingsOption key={key}>
        <Tooltip title={t(`${i18nKey}_desc`)}>
          <div>{t(i18nKey)}</div>
        </Tooltip>
        <Switch
          disabled={disabled}
          checked={!disabled && value}
          onChange={(next) => patch({ [key]: next })}
        />
      </SettingsOption>
    );
  };

  const numberField = (
    key: string,
    fallback: number,
    opts: { min?: number; max?: number; step?: number } = {},
  ) => (
    <SettingsOption key={key}>
      <Tooltip title={t(`weg.predictiveDock.${key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)}_desc`)}>
        <div>{t(`weg.predictiveDock.${key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)}`)}</div>
      </Tooltip>
      <InputNumber
        disabled={!enabled}
        min={opts.min ?? 0}
        max={opts.max ?? 1_000_000}
        step={opts.step ?? 0.05}
        value={toNumber(predictiveDock[key], fallback)}
        onChange={(value) => patch({ [key]: typeof value === "number" ? value : fallback })}
      />
    </SettingsOption>
  );

  const editorField = (
    labelKey: string,
    control: ReactNode,
    descriptionKey?: string,
  ) => (
    <SettingsOption key={labelKey}>
      <Tooltip title={descriptionKey ? t(descriptionKey) : undefined}>
        <div>{t(labelKey)}</div>
      </Tooltip>
      {control}
    </SettingsOption>
  );

const multiHopModelLabel = (id: string | null | undefined): string => {
  if (!id) return "Multi-Hop-1";
  return id.startsWith("multihop") ? "Multi-Hop-1" : id;
};

  return (
    <SettingsGroup>
      <div style={{ display: "flex", flexWrap: "wrap", alignItems: "baseline", gap: 8 }}>
        <strong style={{ fontSize: 13 }}>NAI Multi-Hop</strong>
        <span style={{ fontSize: 12, opacity: 0.75 }}>Multi-Hop-1</span>
        <span style={{ fontSize: 11, opacity: 0.55 }}>Multi-hop intent graphs</span>
        <span style={{ fontSize: 11, opacity: 0.55 }}>LUSI runtime</span>
      </div>
      <div style={{ fontSize: 11, opacity: 0.65, marginBottom: 6 }}>
        {t("weg.predictiveDock.multi_hop_tagline")}
      </div>
      <SettingsSubGroup label={t("weg.predictiveDock.label")}>
        {toggle("enabled", true, { requiresEnabled: false })}
        {toggle("shadowOnly", false)}
        {toggle("debugOverlay", false)}
        {toggle("surfacePredictedWindow", true, { requiresWindowLevel: true })}
      </SettingsSubGroup>

      <SettingsSubGroup label={t("weg.predictiveDock.profiles")}>
        <SettingsOption>
          <Tooltip title={t("weg.predictiveDock.active_profile_desc")}>
            <div>{t("weg.predictiveDock.active_profile")}</div>
          </Tooltip>
          <div style={{ display: "flex", gap: 4, minWidth: 0 }}>
            <Select
              style={{ minWidth: 190 }}
              value={activeProfileId}
              onChange={(id) => void applyProfile(id)}
              options={profiles.map((profile) => ({
                value: profile.id,
                label: `${profile.name}${profile.builtin ? "" : " · custom"}`,
              }))}
            />
            <Button
              disabled={!activeProfile || activeProfile.builtin}
              onClick={openEditor}
              title={t("weg.predictiveDock.profile_edit")}
            >
              {t("weg.predictiveDock.profile_edit")}
            </Button>
          </div>
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.predictiveDock.profile_actions")}</div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 4, justifyContent: "flex-end" }}>
            <Button onClick={() => void duplicateProfile()} disabled={busy}>
              {t("weg.predictiveDock.profile_duplicate")}
            </Button>
            <Button
              onClick={deleteProfile}
              disabled={busy || !activeProfile || activeProfile.builtin || BUILTIN_IDS.has(activeProfile.id)}
            >
              {t("weg.predictiveDock.profile_delete")}
            </Button>
            <Button onClick={() => void exportProfiles()} disabled={busy}>
              {t("weg.predictiveDock.profile_export")}
            </Button>
            <Button onClick={() => setImportOpen(true)} disabled={busy}>
              {t("weg.predictiveDock.profile_import")}
            </Button>
            <Button onClick={resetProfiles} disabled={busy}>
              {t("weg.predictiveDock.profile_reset")}
            </Button>
          </div>
        </SettingsOption>
        {activeProfile?.builtin && (
          <SettingsOption>
            <span style={{ color: "var(--ant-color-text-secondary)", fontSize: 12 }}>
              {t("weg.predictiveDock.profile_builtin")}
            </span>
          </SettingsOption>
        )}
        <SettingsOption>
          <span style={{ color: "var(--ant-color-text-secondary)", fontSize: 12 }}>
            {t("weg.predictiveDock.profile_modified_hint")}
          </span>
        </SettingsOption>
      </SettingsSubGroup>

      <SettingsSubGroup label={t("weg.predictiveDock.target_label")}>
        <SettingsOption>
          <Tooltip title={t("weg.predictiveDock.browser_tab_granularity_desc")}>
            <div>{t("weg.predictiveDock.browser_tab_granularity")}</div>
          </Tooltip>
          <Select
            style={{ minWidth: 210 }}
            value={predictiveDock.browserTabGranularity ?? BrowserTabGranularity.Window}
            onChange={(value) => patch({ browserTabGranularity: value })}
            options={[
              { value: BrowserTabGranularity.App, label: t("weg.predictiveDock.browser_tab_granularity_app") },
              { value: BrowserTabGranularity.Window, label: t("weg.predictiveDock.browser_tab_granularity_window") },
              { value: BrowserTabGranularity.Tab, label: t("weg.predictiveDock.browser_tab_granularity_tab") },
            ]}
          />
        </SettingsOption>
        {toggle("windowLevel", true, { requiresEnabled: false })}
        {toggle("browserTitleChangeFeatures", false, { requiresWindowLevel: true })}
        {toggle("pointerFeatures", true)}
        {toggle("keyboardRateFeatures", false)}
        {toggle("clipboardChangeFeature", false)}
        {numberField("minTransitionsForVisuals", 100, { min: 10, max: 500, step: 1 })}
        {numberField("predictionHorizonMs", 3000, { min: 500, max: 30_000, step: 250 })}
      </SettingsSubGroup>

      <SettingsSubGroup label={t("weg.predictiveDock.shadow_models")}>
        {toggle("shadowModelEnabled", true)}
        <SettingsOption>
          <Tooltip title={t("weg.predictiveDock.shadow_model_desc")}>
            <div>{t("weg.predictiveDock.shadow_model")}</div>
          </Tooltip>
          <Select
            style={{ minWidth: 210 }}
            value={predictiveDock.shadowModel ?? PredictiveDockShadowModel.MultiHopAndBaselines}
            disabled={!enabled || !predictiveDock.shadowModelEnabled}
            onChange={(value) => patch({ shadowModel: value })}
            options={[
              { value: PredictiveDockShadowModel.None, label: t("weg.predictiveDock.shadow_model_none") },
              { value: PredictiveDockShadowModel.MultiHop, label: t("weg.predictiveDock.shadow_model_multi_hop") },
              {
                value: PredictiveDockShadowModel.MultiHopAndBaselines,
                label: t("weg.predictiveDock.shadow_model_multi_hop_baselines"),
              },
            ]}
          />
        </SettingsOption>
        {toggle("multiHopEnabled", true)}
        {numberField("multiHopHops", 3, { min: 1, max: 3, step: 1 })}
        {toggle("multiHopEta", true)}
        <SettingsOption>
          <Tooltip title={t("weg.predictiveDock.multi_hop_device_desc")}>
            <div>{t("weg.predictiveDock.multi_hop_device")}</div>
          </Tooltip>
          <Select
            style={{ minWidth: 210 }}
            value={predictiveDock.multiHopDevice ?? "Cpu"}
            onChange={(value) => patch({ multiHopDevice: value })}
            options={[
              { value: "Cpu", label: t("weg.predictiveDock.multi_hop_device_cpu") },
              { value: "XeGpu", label: t("weg.predictiveDock.multi_hop_device_xe") },
              { value: "DGpu", label: t("weg.predictiveDock.multi_hop_device_dgpu") },
              { value: "Npu", label: t("weg.predictiveDock.multi_hop_device_npu") },
            ]}
          />
        </SettingsOption>
        <SettingsOption>
          <Tooltip title={t("weg.predictiveDock.multi_hop_primary_desc")}>
            <div>{t("weg.predictiveDock.multi_hop_primary")}</div>
          </Tooltip>
          <Switch
            checked={Boolean(predictiveDock.multiHopPrimary)}
            onChange={(value) => patch({ multiHopPrimary: value })}
          />
        </SettingsOption>

        <SettingsOption>
          <Tooltip title={modelStatus?.reason ?? ""}>
            <div>{t("weg.predictiveDock.model_status")}</div>
          </Tooltip>
          <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-end", gap: 2, minWidth: 0 }}>
            <span style={{ fontSize: 12 }}>
              {modelStatus?.status ?? "—"} · NAI Multi-Hop · {multiHopModelLabel(modelStatus?.activeId)} · LUSI · {modelStatus?.device ?? "—"}
            </span>
            {modelStatus?.reason && (
              <span style={{ color: "var(--ant-color-text-secondary)", fontSize: 11, maxWidth: 340, textAlign: "right" }}>
                {modelStatus.reason}
              </span>
            )}
          </div>
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.predictiveDock.model_checkpoint")}</div>
          <div style={{ display: "flex", gap: 4, flexWrap: "wrap", justifyContent: "flex-end" }}>
            <Select
              style={{ minWidth: 230 }}
              value={selectedModel || undefined}
              onChange={setSelectedModel}
              options={(Array.isArray(modelStatus?.models) ? modelStatus.models : []).map((model) => ({
                value: model.id,
                label: `${multiHopModelLabel(model.id)} · ${(model.bytes / 1024 / 1024).toFixed(1)} MB${model.builtin ? " · bundled" : ""}`,
              }))}
            />
            <Button onClick={() => void promoteModel()} disabled={busy || !selectedModel}>
              {t("weg.predictiveDock.model_promote")}
            </Button>
            <Button onClick={() => void rollbackModel()} disabled={busy || !modelStatus?.previousId}>
              {t("weg.predictiveDock.model_rollback")}
            </Button>
          </div>
        </SettingsOption>
        <SettingsOption>
          <Tooltip title={trainingEnv?.reason ?? ""}>
            <div>{t("weg.predictiveDock.model_train")}</div>
          </Tooltip>
          <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-end", gap: 2 }}>
            <Button onClick={() => void trainModel()} disabled={busy || !trainingEnv?.available}>
              {t("weg.predictiveDock.model_train")}
            </Button>
            <span style={{ color: "var(--ant-color-text-secondary)", fontSize: 11, maxWidth: 320, textAlign: "right" }}>
              {trainingEnv?.available
                ? t("weg.predictiveDock.training_ready")
                : t("weg.predictiveDock.training_unavailable", { reason: trainingEnv?.reason ?? "…" })}
            </span>
          </div>
        </SettingsOption>
        {modelStatus?.training && (
          <SettingsOption>
            <span style={{ fontSize: 12 }}>
              {modelStatus.training.state} · {modelStatus.training.reason}
            </span>
          </SettingsOption>
        )}
        {modelStatus?.offline && (
          <SettingsOption>
            <span style={{ color: "var(--ant-color-text-secondary)", fontSize: 11 }}>
              {t("weg.predictiveDock.offline_metrics", {
                acc1: (modelStatus.offline.acc1 * 100).toFixed(1),
                acc3: (modelStatus.offline.acc3 * 100).toFixed(1),
                walk: (modelStatus.offline.walkForwardAcc1 * 100).toFixed(1),
                n: modelStatus.offline.evaluated,
              })}
            </span>
          </SettingsOption>
        )}
      </SettingsSubGroup>

      <SettingsSubGroup label={t("weg.predictiveDock.calibration_label")}>
        {numberField("abstainThreshold", 0.15, { min: 0, max: 1 })}
        {numberField("minCalibrationSamples", 20, { min: 1, max: 500, step: 1 })}
        {toggle("activationRequiresCalibration", true)}
      </SettingsSubGroup>

      <SettingsSubGroup label={t("weg.predictiveDock.auto_focus_label")}>
        {toggle("automaticFocusEnabled", false)}
        {numberField("automaticFocusMinConfidence", 0.9, { min: 0, max: 1 })}
        {numberField("automaticFocusCooldownMs", 15000, { min: 0, max: 3_600_000, step: 1000 })}
        {numberField("automaticFocusMaxFalseStreak", 3, { min: 1, max: 100, step: 1 })}
        {numberField("automaticFocusSuspendMs", 600000, { min: 0, max: 86_400_000, step: 10_000 })}
      </SettingsSubGroup>

      <SettingsSubGroup label={t("weg.predictiveDock.legacy_neural_label")}>
        {toggle("neuralPrimary", false)}
        <SettingsOption>
          <Tooltip title={t("weg.predictiveDock.neural_lusi_desc")}>
            <div>{t("weg.predictiveDock.neural_lusi")}</div>
          </Tooltip>
          <span style={{ color: "var(--ant-color-text-secondary)", fontSize: 12, alignSelf: "center" }}>
            {t("weg.predictiveDock.neural_lusi_status")}
          </span>
        </SettingsOption>
      </SettingsSubGroup>

      <Modal
        open={editorOpen}
        title={t("weg.predictiveDock.profile_edit")}
        onCancel={() => setEditorOpen(false)}
        onOk={() => void saveEditor()}
        okText={t("weg.predictiveDock.profile_save")}
        cancelText={t("weg.predictiveDock.profile_cancel")}
        confirmLoading={busy}
        width={640}
      >
        {editor && (
          <div style={{ display: "flex", flexDirection: "column", gap: 4, maxHeight: "60vh", overflowY: "auto" }}>
            {editorField(
              "weg.predictiveDock.profile_name",
              <Input
                value={editor.name}
                onChange={(event) => setEditor({ ...editor, name: (event.target as HTMLInputElement).value })}
                style={{ width: 240 }}
              />,
            )}
            {editorField(
              "weg.predictiveDock.browser_tab_granularity",
              <Select
                style={{ width: 240 }}
                value={editor.browserTabGranularity}
                onChange={(value) => setEditor({ ...editor, browserTabGranularity: value })}
                options={[
                  { value: BrowserTabGranularity.App, label: t("weg.predictiveDock.browser_tab_granularity_app") },
                  { value: BrowserTabGranularity.Window, label: t("weg.predictiveDock.browser_tab_granularity_window") },
                  { value: BrowserTabGranularity.Tab, label: t("weg.predictiveDock.browser_tab_granularity_tab") },
                ]}
              />,
              "weg.predictiveDock.browser_tab_granularity_desc",
            )}
            {editorField(
              "weg.predictiveDock.min_transitions_for_visuals",
              <InputNumber
                min={10}
                max={500}
                value={editor.minTransitionsForVisuals}
                onChange={(value) => setEditor({ ...editor, minTransitionsForVisuals: value ?? 100 })}
              />,
              "weg.predictiveDock.min_transitions_for_visuals_desc",
            )}
            {(
              [
                ["strengthBandBreath", 0.25],
                ["strengthBandHalo", 0.4],
                ["strengthBandStrong", 0.6],
                ["strengthBandPulse", 0.75],
                ["activationThreshold", 0.4],
                ["deactivationThreshold", 0.2],
              ] as const
            ).map(([key, fallback]) =>
              editorField(
                `weg.predictiveDock.${key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)}`,
                <InputNumber
                  min={0}
                  max={1}
                  step={0.05}
                  value={toNumber((editor as AnySettings)[key], fallback)}
                  onChange={(value) =>
                    setEditor({ ...editor, [key]: typeof value === "number" ? value : fallback })
                  }
                />,
                `weg.predictiveDock.${key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)}_desc`,
              ),
            )}
            {editorField(
              "weg.predictiveDock.prediction_horizon_ms",
              <InputNumber
                min={500}
                max={30_000}
                step={250}
                value={editor.predictionHorizonMs}
                onChange={(value) => setEditor({ ...editor, predictionHorizonMs: value ?? 3000 })}
              />,
              "weg.predictiveDock.prediction_horizon_ms_desc",
            )}
            {editorField(
              "weg.predictiveDock.automatic_focus_enabled",
              <Switch
                checked={editor.automaticFocus}
                onChange={(value) => setEditor({ ...editor, automaticFocus: value })}
              />,
              "weg.predictiveDock.automatic_focus_enabled_desc",
            )}
            {editorField(
              "weg.predictiveDock.multi_hop_enabled",
              <Switch
                checked={editor.multiHopEnabled}
                onChange={(value) => setEditor({ ...editor, multiHopEnabled: value })}
              />,
              "weg.predictiveDock.multi_hop_enabled_desc",
            )}
            {editorField(
              "weg.predictiveDock.multi_hop_hops",
              <InputNumber
                min={1}
                max={3}
                value={editor.multiHopHops}
                onChange={(value) => setEditor({ ...editor, multiHopHops: value ?? 3 })}
              />,
              "weg.predictiveDock.multi_hop_hops_desc",
            )}
            {editorField(
              "weg.predictiveDock.shadow_model_enabled",
              <Switch
                checked={editor.shadowModelEnabled}
                onChange={(value) => setEditor({ ...editor, shadowModelEnabled: value })}
              />,
              "weg.predictiveDock.shadow_model_enabled_desc",
            )}
          </div>
        )}
      </Modal>

      <Modal
        open={importOpen}
        title={t("weg.predictiveDock.profile_import")}
        onCancel={() => setImportOpen(false)}
        onOk={() => void importProfiles()}
        okText={t("weg.predictiveDock.profile_import")}
        cancelText={t("weg.predictiveDock.profile_cancel")}
        confirmLoading={busy}
        width={560}
      >
        <p>{t("weg.predictiveDock.profile_import_hint")}</p>
        <Input.TextArea
          rows={10}
          value={importText}
          onChange={(event) => setImportText((event.target as HTMLTextAreaElement).value)}
          placeholder='{"version":1,"profiles":[...]}'
        />
      </Modal>

      <Modal
        open={Boolean(exportText)}
        title={t("weg.predictiveDock.profile_export")}
        onCancel={() => setExportText("")}
        footer={[
          <Button key="copy" onClick={() => void navigator.clipboard.writeText(exportText)}>
            {t("weg.predictiveDock.profile_copy")}
          </Button>,
          <Button key="close" onClick={() => setExportText("")}>
            {t("weg.predictiveDock.profile_cancel")}
          </Button>,
        ]}
        width={560}
      >
        <p>{t("weg.predictiveDock.profile_export_hint")}</p>
        <Input.TextArea rows={10} readOnly value={exportText} />
      </Modal>
    </SettingsGroup>
  );
};
