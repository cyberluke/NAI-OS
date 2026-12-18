import { process } from "@seelen-ui/lib/tauri";
import { restartNaiOs } from "../../modules/shared/restart.ts";
import { ResourceText } from "libs/ui/react/components/ResourceText/index.tsx";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Button, Input } from "antd";
import React, { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { NavLink, useLocation, useNavigate, useSearchParams } from "react-router";

import { RouteExtraInfo } from "./ExtraInfo.tsx";
import { UpdateButton } from "./UpdateButton.tsx";
import cs from "./index.module.css";
import { themes as themeList, widgets as widgetList } from "../../state/resources.ts";
import { hasChanges, needRestart, restoreToLastSaved, saveSettings } from "../../state/mod.ts";

const SETTINGS_INDEX = [
  { q: "language date format startup hardware", path: "/general" },
  { q: "youtube api key oauth telemetry launcher density onboarding", path: "/general" },
  { q: "shortcuts keyboard rebind", path: "/shortcuts" },
  { q: "monitor widget assignment wallpaper", path: "/monitors" },
  { q: "theme editor live preview palette", path: "/resources" },
  { q: "plugin marketplace community", path: "/resources" },
  { q: "update channel backup restore extras", path: "/extras" },
  { q: "devtools overlay widgets debug console", path: "/developer" },
  { q: "agents activities gateway", path: "/agent" },
];

export const Header = () => {
  const location = useLocation();
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const [query, setQuery] = useState("");
  const { t } = useTranslation();
  const hits = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return [];
    return SETTINGS_INDEX.filter((row) =>
      row.q.includes(needle) || needle.split(" ").every((part) => row.q.includes(part))
    );
  }, [query]);

  const SaveOrQuit = async () => {
    if (hasChanges.value) {
      await saveSettings();
      if (needRestart.value) {
        await restartNaiOs();
      }
    } else {
      await getCurrentWebviewWindow().close();
    }
  };

  const saveBtnLabel = needRestart.value ? t("save_and_restart") : t("ok");

  let label: React.ReactNode = <span>null!?</span>;
  let parts = location.pathname === "/" ? ["home"] : location.pathname.split("/").filter(Boolean);

  if (parts[0] === "widget") {
    const widgetId = searchParams.get("id");
    const widget = widgetList.value.find((w) => w.id === widgetId);
    label = widget ? <ResourceText text={widget.metadata.displayName} /> : <span>{widgetId}</span>;
  } else if (parts[0] === "theme") {
    const themeId = searchParams.get("id");
    const theme = themeList.value.find((t) => t.id === themeId);
    label = theme ? <ResourceText text={theme.metadata.displayName} /> : <span>{themeId}</span>;
  } else {
    if (parts[0] === "wallpaper") {
      parts = ["resources", "wallpaper", "config"];
    }

    label = parts.map((part, idx) => (
      <React.Fragment key={part}>
        {idx !== parts.length - 1
          ? (
            <NavLink to={`/${parts.slice(0, idx + 1).join("/")}`} className={cs.part}>
              {t(`header.labels.${part}`)}
            </NavLink>
          )
          : <span className={cs.part}>{t(`header.labels.${part}`)}</span>}
        {++idx < parts.length ? ">" : ""}
      </React.Fragment>
    ));
  }

  const ExtraInfo = RouteExtraInfo[location.pathname];

  return (
    <div className={cs.header}>
      <div className={cs.title}>
        {label}
        {ExtraInfo && <ExtraInfo />}
      </div>
      <div className={cs.actions}>
        <div className={cs.search}>
          <Input
            allowClear
            size="small"
            placeholder={t("settings_search")}
            value={query}
            onChange={(e) => setQuery(e.currentTarget.value)}
          />
          {hits.length > 0 && (
            <div className={cs.searchHits}>
              {hits.map((hit) => (
                <button
                  key={hit.path + hit.q}
                  type="button"
                  onClick={() => {
                    navigate(hit.path);
                    setQuery("");
                  }}
                >
                  {hit.path}
                </button>
              ))}
            </div>
          )}
        </div>
        <UpdateButton />
        <Button
          style={{ minWidth: 60 }}
          type="default"
          danger
          disabled={!hasChanges.value}
          onClick={restoreToLastSaved}
        >
          {t("cancel")}
        </Button>
        <Button
          style={{ minWidth: 64 }}
          type="primary"
          onClick={SaveOrQuit}
        >
          {hasChanges.value ? saveBtnLabel : t("ok")}
        </Button>
      </div>
    </div>
  );
};
