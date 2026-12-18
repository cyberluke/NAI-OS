import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
import { Button, Skeleton, Tag } from "antd";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { NAI_BUILD } from "@buildFlags";

import cs from "./index.module.css";

interface Source<T> {
  ok: boolean;
  value: T | null;
  error: string | null;
}

async function source<T>(
  command: TerminalCommand,
  arg?: Record<string, unknown>,
): Promise<Source<T>> {
  try {
    const value = await terminalBus.invoke<T>(command, arg);
    return { ok: true, value: value ?? null, error: null };
  } catch (error) {
    return { ok: false, value: null, error: String(error) };
  }
}

export function Connections() {
  const { t } = useTranslation();

  const [youtube, setYoutube] = useState<Record<string, any> | null>(null);
  const [cast, setCast] = useState<Record<string, any> | null>(null);
  const [club, setClub] = useState<Record<string, any> | null>(null);
  const [kelvin, setKelvin] = useState<{ paired: boolean; verified?: boolean; error?: string } | null>(null);
  const [kelvinBusy, setKelvinBusy] = useState(false);
  const [kelvinError, setKelvinError] = useState("");

  async function kelvinAction(
    command: TerminalCommand.NaiKelvinPair | TerminalCommand.NaiKelvinUnpair | TerminalCommand.NaiKelvinStatus,
  ) {
    setKelvinBusy(true);
    setKelvinError("");
    try {
      setKelvin(await terminalBus.invoke<{ paired: boolean; verified?: boolean; error?: string }>(command));
    } catch (error) {
      setKelvinError(String(error));
    } finally {
      setKelvinBusy(false);
    }
  }

  useEffect(() => {
    void kelvinAction(TerminalCommand.NaiKelvinStatus);
  }, []);

  async function refresh() {
    const [yt, cs, cl] = await Promise.all([
      source<Record<string, any>>(TerminalCommand.NaiYoutubeOauthStatus),
      source<Record<string, any>>(TerminalCommand.NaiCastStatus),
      source<Record<string, any>>(TerminalCommand.NaiClubStatus),
    ]);
    setYoutube(yt.value);
    setCast(cs.value);
    setClub(cl.value);
  }

  useEffect(() => {
    let mounted = true;
    async function load() {
      const [yt, cs, cl] = await Promise.all([
        source<Record<string, any>>(TerminalCommand.NaiYoutubeOauthStatus),
        source<Record<string, any>>(TerminalCommand.NaiCastStatus),
        source<Record<string, any>>(TerminalCommand.NaiClubStatus),
      ]);
      if (!mounted) return;
      setYoutube(yt.value);
      setCast(cs.value);
      setClub(cl.value);
    }
    void load();
    const unsubs: Array<() => void> = [];
    for (const ev of [
      TerminalEvent.NaiYoutubeChanged,
      TerminalEvent.NaiCastChanged,
      TerminalEvent.NaiClubChanged,
    ]) {
      void terminalBus
        .subscribe(ev, () => {
          if (mounted) void load();
        })
        .then((fn) => {
          if (mounted) {
            unsubs.push(fn);
          } else {
            fn();
          }
        })
        .catch(() => {});
    }
    return () => {
      mounted = false;
      for (const fn of unsubs) fn();
    };
  }, []);

  return (
    <div className={cs.page}>
      <section className={cs.group}>
        <h2>{t("connections.kelvin.title")}</h2>
        <div className={cs.card}>
          <p>{t("connections.kelvin.description")}</p>
          <Tag color={kelvin?.verified ? "green" : kelvin?.paired ? "orange" : "default"}>
            {kelvin?.verified
              ? t("connections.connected")
              : kelvin?.paired
              ? t("connections.kelvin.unavailable")
              : t("connections.not_connected")}
          </Tag>
          <p>{t("connections.kelvin.privacy")}</p>
          {(kelvinError || kelvin?.error) && <p className={cs.error}>{kelvinError || kelvin?.error}</p>}
          <div className={cs.actions}>
            <Button type="primary" loading={kelvinBusy} onClick={() => kelvinAction(TerminalCommand.NaiKelvinPair)}>
              {t("connections.kelvin.pair")}
            </Button>
            <Button disabled={kelvinBusy} onClick={() => kelvinAction(TerminalCommand.NaiKelvinStatus)}>
              {t("connections.kelvin.verify")}
            </Button>
            <Button
              danger
              disabled={kelvinBusy || !kelvin?.paired}
              onClick={() => kelvinAction(TerminalCommand.NaiKelvinUnpair)}
            >
              {t("connections.kelvin.unpair")}
            </Button>
          </div>
        </div>
      </section>
      <section className={cs.group}>
        <h2>{t("connections.youtube.title")}</h2>
        {!youtube && <Skeleton active paragraph={{ rows: 2 }} />}
        {youtube && (
          <div className={cs.card}>
            <div className={cs.cardRow}>
              <span className={cs.label}>{t("connections.youtube.account")}</span>
              <Tag color={youtube.signedIn ? "green" : "default"}>
                {youtube.signedIn ? t("connections.connected") : t("connections.not_connected")}
              </Tag>
            </div>
            <div className={cs.cardRow}>
              <span className={cs.label}>{t("connections.youtube.oauth_status")}</span>
              <span className={cs.value}>{youtube.state ?? "-"}</span>
            </div>
            <div className={cs.cardRow}>
              <span className={cs.label}>{t("connections.youtube.scopes")}</span>
              <code className={cs.mono}>youtube.readonly</code>
            </div>
            <div className={cs.cardRow}>
              <span className={cs.label}>{t("connections.youtube.credentials")}</span>
              <span className={cs.value}>
                {t("connections.youtube.api_key")}:{" "}
                {youtube.hasApiKey ? t("connections.present") : t("connections.missing")} ·{" "}
                {t("connections.youtube.client_secret")}:{" "}
                {youtube.hasClientSecret ? t("connections.present") : t("connections.missing")}
              </span>
            </div>
            {youtube.error && <p className={cs.error}>{youtube.error}</p>}
            <div className={cs.actions}>
              <Button
                type="primary"
                disabled={youtube.busy}
                loading={youtube.busy}
                onClick={async () => {
                  await terminalBus.invoke(TerminalCommand.NaiYoutubeOauthStart).catch(() => undefined);
                  await refresh();
                }}
              >
                {t("connections.youtube.reconnect")}
              </Button>
              <Button
                danger
                disabled={!youtube.signedIn}
                onClick={async () => {
                  await terminalBus.invoke(TerminalCommand.NaiYoutubeSignOut).catch(() => undefined);
                  await refresh();
                }}
              >
                {t("connections.sign_out")}
              </Button>
            </div>
          </div>
        )}
      </section>

      {NAI_BUILD.castExperimental && (
        <section className={cs.group}>
          <h2>{t("connections.cast.title")}</h2>
          {!cast && <Skeleton active paragraph={{ rows: 2 }} />}
          {cast && (
            <div className={cs.card}>
              <div className={cs.cardRow}>
                <span className={cs.label}>{t("connections.cast.service")}</span>
                <Tag
                  color={cast.kind === "ready" || cast.kind === "casting"
                    ? "green"
                    : cast.kind === "connecting"
                    ? "gold"
                    : "red"}
                >
                  {cast.kind}
                </Tag>
              </div>
              <div className={cs.actions}>
                <Button
                  onClick={async () => {
                    await terminalBus.invoke(TerminalCommand.NaiCastStartExperimental).catch(() => undefined);
                    await refresh();
                  }}
                >
                  {t("connections.cast.start")}
                </Button>
                <Button
                  onClick={async () => {
                    await terminalBus.invoke(TerminalCommand.NaiCastReconnect).catch(() => undefined);
                    await refresh();
                  }}
                >
                  {t("connections.cast.reconnect")}
                </Button>
              </div>
            </div>
          )}
        </section>
      )}

      {NAI_BUILD.v271 && (
        <section className={cs.group}>
          <h2>{t("connections.club.title")}</h2>
          {!club && <Skeleton active paragraph={{ rows: 1 }} />}
          {club && (
            <div className={cs.card}>
              <div className={cs.cardRow}>
                <span className={cs.label}>{club.instance ?? "club.v271.cz"}</span>
                <Tag color={club.signedIn ? "green" : "default"}>
                  {club.signedIn ? t("connections.connected") : t("connections.not_connected")}
                </Tag>
              </div>
              <div className={cs.actions}>
                {!club.signedIn && (
                  <Button
                    onClick={async () => {
                      await terminalBus.invoke(TerminalCommand.NaiClubConnect).catch(() => undefined);
                      await refresh();
                    }}
                  >
                    {t("connections.club.connect")}
                  </Button>
                )}
                {club.signedIn && (
                  <Button
                    onClick={async () => {
                      await terminalBus.invoke(TerminalCommand.NaiClubDisconnect).catch(() => undefined);
                      await refresh();
                    }}
                  >
                    {t("connections.club.disconnect")}
                  </Button>
                )}
              </div>
            </div>
          )}
        </section>
      )}
    </div>
  );
}
