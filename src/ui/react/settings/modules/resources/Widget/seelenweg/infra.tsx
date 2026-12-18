import { HideMode, SeelenWegMode, SeelenWegSide, WegAttentionReveal, WegMiddleClickAction } from "@seelen-ui/lib/types";
import { Icon } from "libs/ui/react/components/Icon/index.tsx";
import { $is_touch_primary } from "libs/ui/react/utils/signals";
import { Button, InputNumber, message, Select, Switch, Tooltip } from "antd";
import { useTranslation } from "react-i18next";

import { OptionsFromEnum } from "../../../shared/utils/app.ts";
import { getWegConfig, importFromWindowsTaskbar, patchWegConfig } from "./application.ts";
import { getDevTools } from "../../../developer/application.ts";
import { SettingsGroup, SettingsOption, SettingsSubGroup } from "../../../../components/SettingsBox/index.tsx";
import { PredictiveDockSection } from "./PredictiveDockSection.tsx";
import Compact from "antd/es/space/Compact";

export const SeelenWegSettings = () => {
  const settings = getWegConfig();
  const isTouchPrimary = $is_touch_primary.value;
  const devTools = getDevTools();

  const { t } = useTranslation();

  const handleImportTaskbarItems = async () => {
    try {
      const count = await importFromWindowsTaskbar();
      if (count === 0) {
        message.info(t("weg.import_no_items"));
      } else {
        message.success(t("weg.import_success", { count }));
      }
    } catch (error) {
      message.error(t("weg.import_error"));
      console.error("Failed to import taskbar items:", error);
    }
  };

  return (
    <>
      <SettingsGroup>
        <SettingsSubGroup label={t("weg.label")}>
          <SettingsOption>
            <div>{t("weg.width")}</div>
            <Select
              style={{ width: "120px" }}
              value={settings.mode}
              options={OptionsFromEnum(t, SeelenWegMode, "weg.mode")}
              onChange={(value) => patchWegConfig({ mode: value })}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.dock_side")}</div>
            <Compact>
              {Object.values(SeelenWegSide).map((side) => (
                <Button
                  key={side}
                  type={side === settings.position ? "primary" : "default"}
                  onClick={() => patchWegConfig({ position: side })}
                >
                  <Icon iconName={`CgToolbar${side}`} size={18} />
                </Button>
              ))}
            </Compact>
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.margin")}</div>
            <InputNumber
              value={settings.margin}
              onChange={(value) => patchWegConfig({ margin: value || 0 })}
              min={0}
              max={40}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.padding")}</div>
            <InputNumber
              value={settings.padding}
              onChange={(value) => patchWegConfig({ padding: value || 0 })}
              min={0}
              max={40}
            />
          </SettingsOption>
        </SettingsSubGroup>
      </SettingsGroup>

      <SettingsGroup>
        <SettingsSubGroup
          label={
            <SettingsOption>
              <b>{t("weg.auto_hide")}</b>
              {/* disabled on touch devices: autohide requires hover/pointer events that touchscreens don't fire */}
              <Tooltip
                title={isTouchPrimary ? t("weg.auto_hide_touch_disabled") : undefined}
              >
                <Select
                  style={{ width: "120px" }}
                  value={settings.hideMode}
                  options={OptionsFromEnum(t, HideMode, "weg.hide_mode")}
                  onChange={(value) => patchWegConfig({ hideMode: value })}
                  disabled={isTouchPrimary}
                />
              </Tooltip>
            </SettingsOption>
          }
        >
          <SettingsOption>
            <span>{t("weg.delay_to_show")} (ms)</span>
            <InputNumber
              value={settings.delayToShow}
              min={0}
              max={10000}
              disabled={settings.hideMode === HideMode.Never || isTouchPrimary}
              onChange={(value) => patchWegConfig({ delayToShow: value || 0 })}
            />
          </SettingsOption>
          <SettingsOption>
            <span>{t("weg.delay_to_hide")} (ms)</span>
            <InputNumber
              value={settings.delayToHide}
              min={0}
              max={10000}
              disabled={settings.hideMode === HideMode.Never || isTouchPrimary}
              onChange={(value) => patchWegConfig({ delayToHide: value || 0 })}
            />
          </SettingsOption>
          <SettingsOption>
            <span>{t("weg.reveal_on_attention.label")}</span>
            <Select
              style={{ width: "160px" }}
              value={settings.revealOnAttention}
              options={OptionsFromEnum(t, WegAttentionReveal, "weg.reveal_on_attention")}
              disabled={settings.hideMode === HideMode.Never || isTouchPrimary}
              onChange={(value) => patchWegConfig({ revealOnAttention: value })}
            />
          </SettingsOption>
        </SettingsSubGroup>
      </SettingsGroup>

      <SettingsGroup>
        <SettingsSubGroup label={t("weg.filtering")}>
          <SettingsOption>
            <div>{t("weg.items.temporal_visibility.label")}</div>
            <Select
              style={{ width: "120px" }}
              value={settings.temporalItemsVisibility}
              options={[
                { value: "All", label: t("weg.items.temporal_visibility.all") },
                {
                  value: "OnMonitor",
                  label: t("weg.items.temporal_visibility.on_monitor"),
                },
                {
                  value: "OnWorkspace",
                  label: t("weg.items.temporal_visibility.on_workspace"),
                },
              ]}
              onChange={(value) => patchWegConfig({ temporalItemsVisibility: value })}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.items.pinned_visibility.label")}</div>
            <Select
              style={{ width: "120px" }}
              value={settings.pinnedItemsVisibility}
              options={[
                {
                  value: "Always",
                  label: t("weg.items.pinned_visibility.always"),
                },
                {
                  value: "WhenPrimary",
                  label: t("weg.items.pinned_visibility.when_primary"),
                },
              ]}
              onChange={(value) => patchWegConfig({ pinnedItemsVisibility: value })}
            />
          </SettingsOption>
        </SettingsSubGroup>
      </SettingsGroup>

      <SettingsGroup>
        <SettingsSubGroup label={t("weg.items.label")}>
          <SettingsOption>
            <div>{t("weg.items.size")}</div>
            <InputNumber
              value={settings.size}
              onChange={(value) => patchWegConfig({ size: value || 0 })}
              min={16}
              max={128}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.items.gap")}</div>
            <InputNumber
              value={settings.spaceBetweenItems}
              onChange={(value) => patchWegConfig({ spaceBetweenItems: value || 0 })}
              min={0}
              max={40}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.items.show_window_title")}</div>
            <Switch
              checked={settings.showWindowTitle}
              onChange={(value) => patchWegConfig({ showWindowTitle: value })}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.items.show_instance_counter")}</div>
            <Switch
              checked={settings.showInstanceCounter}
              onChange={(value) => patchWegConfig({ showInstanceCounter: value })}
            />
          </SettingsOption>
          <SettingsOption>
            <div>{t("weg.items.split_windows")}</div>
            <Switch
              checked={settings.splitWindows}
              onChange={(value) => patchWegConfig({ splitWindows: value })}
            />
          </SettingsOption>
        </SettingsSubGroup>
      </SettingsGroup>

      <SettingsGroup>
        <SettingsOption
          label={t("weg.items.middle_click_action.label")}
          action={
            <Select
              style={{ width: "160px" }}
              value={settings.middleClickAction}
              options={[
                {
                  value: WegMiddleClickAction.CloseApp,
                  label: t("weg.items.middle_click_action.close_app"),
                },
                {
                  value: WegMiddleClickAction.OpenNewInstance,
                  label: t("weg.items.middle_click_action.open_new_instance"),
                },
              ]}
              onChange={(value) => patchWegConfig({ middleClickAction: value })}
            />
          }
        />
      </SettingsGroup>

      {devTools && (
        <SettingsGroup>
          <SettingsOption>
            <b>{t("weg.show_end_task")}</b>
            <Switch
              checked={settings.showEndTask}
              onChange={(value) => patchWegConfig({ showEndTask: value })}
            />
          </SettingsOption>
        </SettingsGroup>
      )}

      <SettingsGroup>
        <SettingsOption>
          <div>{t("weg.import_from_taskbar.label")}</div>
          <Button onClick={handleImportTaskbarItems}>
            {t("weg.import_from_taskbar.button")}
          </Button>
        </SettingsOption>
      </SettingsGroup>

      <WindowPreviewSection settings={settings} />
      <AutomationSection settings={settings} />
      <PredictiveDockSection settings={settings} />
    </>
  );
};

type AnySettings = Record<string, any>;

const ORDERING_OPTIONS = [
  { value: "Manual" },
  { value: "Stable" },
  { value: "Mru" },
  { value: "Alphabetical" },
  { value: "ApplicationDefined" },
  { value: "Hybrid" },
];

/// Maps a strategy value to the i18n key suffix (`ApplicationDefined` ->
/// `application_defined`, everything else lowercase).
function orderingKey(value: string): string {
  return value === "ApplicationDefined" ? "application_defined" : value.toLowerCase();
}

const WindowPreviewSection = ({ settings }: { settings: AnySettings }) => {
  const { t } = useTranslation();
  const preview: AnySettings = settings.preview ?? {};

  const patch = (value: Partial<AnySettings>) => patchWegConfig({ preview: { ...preview, ...value } } as any);

  return (
    <SettingsGroup>
      <SettingsSubGroup label={t("weg.preview.label")}>
        <SettingsOption>
          <div>{t("weg.preview.trigger")}</div>
          <Select
            style={{ width: "140px" }}
            value={preview.trigger ?? "Hover"}
            options={[
              { value: "Hover", label: t("weg.preview.trigger_hover") },
              { value: "Click", label: t("weg.preview.trigger_click") },
              {
                value: "HoverAndClick",
                label: t("weg.preview.trigger_hover_and_click"),
              },
            ]}
            onChange={(value) => patch({ trigger: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.anchor_to_icon")}</div>
          <Switch
            checked={preview.anchorToIcon ?? true}
            onChange={(value) => patch({ anchorToIcon: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.card_width")}</div>
          <InputNumber
            value={preview.cardWidth}
            min={0}
            max={1024}
            onChange={(value) => patch({ cardWidth: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.card_height")}</div>
          <InputNumber
            value={preview.cardHeight}
            min={0}
            max={1024}
            onChange={(value) => patch({ cardHeight: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.aspect_mode")}</div>
          <Select
            style={{ width: "140px" }}
            value={preview.aspectRatioMode ?? "SourceWindow"}
            options={[
              { value: "SourceWindow", label: t("weg.preview.aspect_source") },
              { value: "Fixed", label: t("weg.preview.aspect_fixed") },
            ]}
            onChange={(value) => patch({ aspectRatioMode: value })}
          />
        </SettingsOption>
        {preview.aspectRatioMode === "Fixed" && (
          <SettingsOption>
            <div>{t("weg.preview.aspect_ratio")}</div>
            <InputNumber
              value={preview.aspectRatioNum}
              min={1}
              max={64}
              onChange={(value) => patch({ aspectRatioNum: value || 16 })}
            />
          </SettingsOption>
        )}
        <SettingsOption>
          <div>{t("weg.preview.single_row")}</div>
          <Switch
            checked={preview.singleRow ?? false}
            onChange={(value) => patch({ singleRow: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.auto_grid")}</div>
          <Switch
            checked={preview.autoGrid ?? true}
            disabled={preview.singleRow ?? false}
            onChange={(value) => patch({ autoGrid: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.columns")}</div>
          <InputNumber
            value={preview.columns}
            min={1}
            max={12}
            disabled={(preview.autoGrid ?? true) || (preview.singleRow ?? false)}
            onChange={(value) => patch({ columns: value || 1 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.min_columns")}</div>
          <InputNumber
            value={preview.minColumns}
            min={1}
            max={12}
            disabled={preview.singleRow ?? false}
            onChange={(value) => patch({ minColumns: value || 1 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.max_columns")}</div>
          <InputNumber
            value={preview.maxColumns}
            min={1}
            max={12}
            disabled={preview.singleRow ?? false}
            onChange={(value) => patch({ maxColumns: value || 1 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.max_rows")}</div>
          <InputNumber
            value={preview.maxRows}
            min={1}
            max={8}
            disabled={preview.singleRow ?? false}
            onChange={(value) => patch({ maxRows: value || 1 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.max_width")}</div>
          <InputNumber
            value={preview.maxPopupWidth}
            min={160}
            max={2560}
            onChange={(value) => patch({ maxPopupWidth: value || 256 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.max_height")}</div>
          <InputNumber
            value={preview.maxPopupHeight}
            min={120}
            max={1440}
            onChange={(value) => patch({ maxPopupHeight: value || 256 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.gap")}</div>
          <InputNumber
            value={preview.gap}
            min={0}
            max={64}
            onChange={(value) => patch({ gap: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.padding")}</div>
          <InputNumber
            value={preview.padding}
            min={0}
            max={64}
            onChange={(value) => patch({ padding: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.radius")}</div>
          <InputNumber
            value={preview.borderRadius}
            min={0}
            max={48}
            onChange={(value) => patch({ borderRadius: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.animated")}</div>
          <Switch
            checked={preview.animated ?? true}
            onChange={(value) => patch({ animated: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.animation_duration")}</div>
          <InputNumber
            value={preview.animationDuration}
            min={0}
            max={1000}
            onChange={(value) => patch({ animationDuration: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.titles")}</div>
          <Select
            style={{ width: "140px" }}
            value={preview.showTitles ? (preview.titleLines ?? "OneLine") : "Hidden"}
            options={[
              { value: "Hidden", label: t("weg.preview.titles_hidden") },
              { value: "OneLine", label: t("weg.preview.titles_one_line") },
              { value: "TwoLines", label: t("weg.preview.titles_two_lines") },
            ]}
            onChange={(value) =>
              patch(
                value === "Hidden" ? { showTitles: false } : { showTitles: true, titleLines: value },
              )}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.compact_titles")}</div>
          <Switch
            checked={preview.compactTitles ?? true}
            disabled={!preview.showTitles}
            onChange={(value) => patch({ compactTitles: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.app_aware_titles")}</div>
          <Switch
            checked={preview.applicationAwareTitles ?? true}
            disabled={!preview.showTitles}
            onChange={(value) => patch({ applicationAwareTitles: value })}
          />
        </SettingsOption>
        <SettingsOption
          label={t("weg.preview.ordering")}
          description={t(`weg.preview.ordering_${orderingKey(preview.ordering ?? "Manual")}_desc`)}
          action={
            <Select
              style={{ width: "260px" }}
              value={preview.ordering ?? "Manual"}
              options={ORDERING_OPTIONS.map((o) => ({
                value: o.value,
                label: t(`weg.preview.ordering_${orderingKey(o.value)}`),
                description: t(`weg.preview.ordering_${orderingKey(o.value)}_desc`),
              }))}
              optionRender={(option) => {
                const data = (option as any).data ?? option;
                return (
                  <div style={{ lineHeight: 1.35 }}>
                    <div>{data.label}</div>
                    <div style={{ fontSize: 12, opacity: 0.65, whiteSpace: "normal" }}>
                      {data.description}
                    </div>
                  </div>
                );
              }}
              onChange={(value) => patch({ ordering: value })}
            />
          }
        />
        <SettingsOption>
          <div>{t("weg.preview.grouped_click_label")}</div>
          <Select
            style={{ width: "160px" }}
            value={preview.groupedClickAction ?? "OpenPreview"}
            options={[
              {
                value: "OpenPreview",
                label: t("weg.preview.grouped_click_preview"),
              },
              {
                value: "ActivateLastUsed",
                label: t("weg.preview.grouped_click_last_used"),
              },
              {
                value: "MinimizeRestoreGroup",
                label: t("weg.preview.grouped_click_minimize_restore"),
              },
            ]}
            onChange={(value) => patch({ groupedClickAction: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.hover_open_delay")}</div>
          <InputNumber
            value={preview.hoverOpenDelay}
            min={0}
            max={5000}
            onChange={(value) => patch({ hoverOpenDelay: value || 0 })}
          />
        </SettingsOption>
        {
          /* `hoverCloseDelay`, `pointerGraceRegion` and `keepOpenOnTraversal` are
            intentionally not exposed anymore: the preview is hard-gated and is
            dismissed only by explicit actions (card click, click on the owning
            dock item, Esc), never by the pointer leaving the icon/dock. */
        }
        <SettingsOption>
          <div>{t("weg.preview.cache_enabled")}</div>
          <Switch
            checked={preview.cacheEnabled ?? true}
            onChange={(value) => patch({ cacheEnabled: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.prepared_entries")}</div>
          <InputNumber
            value={preview.cacheMemoryBudget}
            min={2}
            max={512}
            onChange={(value) => patch({ cacheMemoryBudget: value || 2 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.stale_while_refresh")}</div>
          <Switch
            checked={preview.staleWhileRefresh ?? true}
            onChange={(value) => patch({ staleWhileRefresh: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.prewarm")}</div>
          <Switch
            checked={preview.prewarmView ?? true}
            onChange={(value) => patch({ prewarmView: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.preview.nearest_first")}</div>
          <Switch
            checked={preview.nearestFirstProjection ?? false}
            onChange={(value) => patch({ nearestFirstProjection: value })}
          />
        </SettingsOption>
      </SettingsSubGroup>
    </SettingsGroup>
  );
};

const AutomationSection = ({ settings }: { settings: AnySettings }) => {
  const { t } = useTranslation();
  const automation: AnySettings = settings.automation ?? {};

  // serde serializes `automation` in camelCase (`flightRecorder`) and also accepts the
  // snake_case aliases (`flight_recorder`) on load. If both spellings end up in the same
  // object, serde rejects the save with "duplicate field". Normalize every key to its
  // canonical camelCase form on each patch so the result is stable and idempotent.
  const toCamel = (key: string) => key.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
  const patch = (value: Partial<AnySettings>) => {
    const merged: AnySettings = {};
    for (const [key, val] of Object.entries(automation)) {
      const camel = toCamel(key);
      if (!(camel in merged)) merged[camel] = val;
    }
    for (const [key, val] of Object.entries(value)) {
      merged[toCamel(key)] = val;
    }
    patchWegConfig({ automation: merged } as any);
  };

  return (
    <SettingsGroup>
      <SettingsSubGroup label={t("weg.automation.label")}>
        <SettingsOption>
          <div>{t("weg.automation.enabled")}</div>
          <Switch
            checked={automation.enabled ?? true}
            onChange={(value) => patch({ enabled: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.automation.rest_enabled")}</div>
          <Switch
            checked={automation.restEnabled ?? automation.rest_enabled ?? true}
            onChange={(value) => patch({ restEnabled: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.automation.rest_port")}</div>
          <InputNumber
            value={automation.restPort ?? automation.rest_port}
            min={0}
            max={65535}
            onChange={(value) => patch({ restPort: value || 0 })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.automation.mcp_enabled")}</div>
          <Switch
            checked={automation.mcpEnabled ?? automation.mcp_enabled ?? true}
            onChange={(value) => patch({ mcpEnabled: value })}
          />
        </SettingsOption>
        <SettingsOption>
          <div>{t("weg.automation.flight_recorder")}</div>
          <Switch
            checked={automation.flightRecorder ?? automation.flight_recorder ?? true}
            onChange={(value) => patch({ flightRecorder: value })}
          />
        </SettingsOption>
      </SettingsSubGroup>
    </SettingsGroup>
  );
};

