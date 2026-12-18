import { terminalBus, TerminalCommand } from "@nai/terminal-bus";
import { Alert, Button, Card, Collapse, Divider, Empty, Input, Progress, Space, Tag, Typography } from "antd";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import cs from "./index.module.css";

interface ProvisioningComponent {
  id: string;
  revision: number;
  title: string;
  description: string;
  kind: "required" | "recommended" | "optional" | string;
  capability: string;
  phase: string;
  platforms: string[];
  dependsOn: string[];
  sizeBytes: number;
  applyType: string;
  manual: boolean;
  status: string;
  detail: string;
  license?: { name?: string; url?: string; eula?: string };
  ui?: { group?: string; link?: string; route?: string; manual?: boolean; units?: string };
}

interface ProvisioningProgress {
  running: boolean;
  component: string;
  title: string;
  phase: string;
  downloaded_bytes: number;
  total_bytes: number;
  ready: number;
  total: number;
  error: string;
  started_at_unix_ms: number;
  finished_at_unix_ms: number;
}

interface ProvisioningStatus {
  manifestVersion: number;
  manifestError?: string;
  appVersion: string;
  running: boolean;
  rebootRequired: boolean;
  progress: ProvisioningProgress;
  components: ProvisioningComponent[];
  capabilities: Record<string, { status: string; reason: string }>;
  pending: string[];
  choices: Record<string, boolean>;
  logs: string[];
}

interface NpilotAgentPrefs {
  baseUrl?: string;
  model?: string;
  [key: string]: unknown;
}

const STATUS_COLOR: Record<string, string> = {
  ready: "green",
  installing: "blue",
  downloading: "blue",
  outdated: "gold",
  failed: "red",
  blocked: "red",
  "needs-config": "gold",
  "needs-manual-install": "gold",
  "not-installed": "default",
  "not-applicable": "default",
};

const KIND_COLOR: Record<string, string> = {
  required: "red",
  recommended: "blue",
  optional: "default",
};

function humanSize(bytes?: number): string {
  if (!bytes || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index++;
  }
  return `${value.toFixed(value >= 10 || index === 0 ? 0 : 1)} ${units[index]}`;
}

export function Provisioning() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [status, setStatus] = useState<ProvisioningStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [endpoint, setEndpoint] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [keyConfigured, setKeyConfigured] = useState(false);
  const [testResult, setTestResult] = useState<string | null>(null);
  const [testModels, setTestModels] = useState<string[]>([]);
  const [backendBusy, setBackendBusy] = useState(false);

  async function refresh() {
    try {
      const next = await terminalBus.invoke<ProvisioningStatus>(TerminalCommand.ProvisioningStatus, {});
      setStatus(next);
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function refreshBackend() {
    try {
      const prefs = (await terminalBus.invoke(TerminalCommand.NaiPrefsGet)) as unknown as {
        npilot?: { agent?: NpilotAgentPrefs };
      };
      const agent = prefs?.npilot?.agent ?? {};
      setEndpoint(String(agent.baseUrl ?? ""));
      setModel(String(agent.model ?? ""));
      const key = await terminalBus.invoke<{
        configured?: boolean;
      }>(TerminalCommand.NaiModelApiKeyStatus, {});
      setKeyConfigured(Boolean(key?.configured));
    } catch {
      setKeyConfigured(false);
    }
  }

  useEffect(() => {
    refresh();
    refreshBackend();
  }, []);

  useEffect(() => {
    if (!status?.running) return;
    const timer = window.setInterval(refresh, 1000);
    return () => window.clearInterval(timer);
  }, [status?.running]);

  const groups = useMemo(() => {
    const map = new Map<string, ProvisioningComponent[]>();
    const list = Array.isArray(status?.components) ? status.components : [];
    for (const component of list) {
      const group = component.ui?.group ?? component.phase ?? "Components";
      map.set(group, [...(map.get(group) ?? []), component]);
    }
    return [...map.entries()];
  }, [status?.components]);

  const hasPending = (Array.isArray(status?.components) ? status.components : []).some(
    (component) =>
      component.kind !== "optional" &&
      component.status !== "ready" &&
      component.status !== "not-applicable",
  );

  const progress = status?.progress;
  const percent = progress?.total_bytes
    ? Math.min(100, Math.round((progress.downloaded_bytes / progress.total_bytes) * 100))
    : progress?.total
      ? Math.min(100, Math.round((progress.ready / progress.total) * 100))
      : 0;

  async function apply(componentId?: string, force = false) {
    setError(null);
    setBusy(componentId ?? "all");
    try {
      await terminalBus.invoke(TerminalCommand.ProvisioningApply, {
        request: componentId ? { components: [componentId], force } : { force: false },
      });
      await refresh();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(null);
    }
  }

  async function cancel() {
    try {
      await terminalBus.invoke(TerminalCommand.ProvisioningCancel, {});
      await refresh();
    } catch (cause) {
      setError(String(cause));
    }
  }

  async function openComponent(component: ProvisioningComponent) {
    if (component.ui?.route) {
      navigate(component.ui.route);
      return;
    }
    const url = component.ui?.link ?? component.license?.url;
    if (url) {
      await terminalBus.invoke(TerminalCommand.ProvisioningOpenUrl, { url }).catch(() => {});
    }
  }

  async function saveBackend() {
    setBackendBusy(true);
    setTestResult(null);
    try {
      const prefs = (await terminalBus.invoke(TerminalCommand.NaiPrefsGet)) as unknown as {
        npilot?: { agent?: NpilotAgentPrefs };
      };
      const agent = {
        ...(prefs?.npilot?.agent ?? {}),
        baseUrl: endpoint.trim(),
        model: model.trim(),
      };
      await terminalBus.invoke(TerminalCommand.NaiPrefsSet, {
        patch: { npilot: { agent } },
      });
      if (apiKey.trim()) {
        await terminalBus.invoke(TerminalCommand.NaiModelApiKeySet, { key: apiKey.trim() });
        setApiKey("");
      }
      await refreshBackend();
      if (endpoint.trim() || model.trim()) {
        // Record the manual backend component as verified once it is configured.
        try {
          await terminalBus.invoke(TerminalCommand.ProvisioningApply, {
            request: { components: ["npilot-backend"], force: true },
          });
        } catch {
          // Detection may not see the saved prefs yet; the next Recheck covers it.
        }
        // The apply command starts the recorder off-thread; give it a beat so
        // the component card reflects the verified backend immediately.
        await new Promise((resolve) => setTimeout(resolve, 700));
      }
      setTestResult(t("provisioning.backend_saved"));
      await refresh();
    } catch (cause) {
      setTestResult(String(cause));
    } finally {
      setBackendBusy(false);
    }
  }

  async function testBackend() {
    setBackendBusy(true);
    setTestResult(null);
    setTestModels([]);
    try {
      const result = await terminalBus.invoke<{ models?: string[]; error?: string | null }>(
        TerminalCommand.NaiModelServerModels,
        {
          baseUrl: endpoint.trim(),
        },
      );
      if (result?.error) {
        setTestResult(result.error);
      } else {
        setTestModels(result?.models ?? []);
        setTestResult(
          t("provisioning.backend_models", { count: (result?.models ?? []).length }),
        );
      }
    } catch (cause) {
      setTestResult(String(cause));
    } finally {
      setBackendBusy(false);
    }
  }

  return (
    <div className={cs.page}>
      <header className={cs.header}>
        <div>
          <Typography.Title level={4} style={{ margin: 0 }}>
            {t("provisioning.title")}
          </Typography.Title>
          <Typography.Text type="secondary">
            {t("provisioning.subtitle")}
          </Typography.Text>
        </div>
        <Space>
          <Button onClick={refresh}>{t("provisioning.refresh")}</Button>
          {status?.running ? (
            <Button danger onClick={cancel}>
              {t("provisioning.cancel")}
            </Button>
          ) : (
            <Button
              type="primary"
              onClick={() => apply()}
              loading={busy === "all"}
              disabled={!hasPending}
            >
              {t("provisioning.apply")}
            </Button>
          )}
        </Space>
      </header>

      <Space size={6} wrap>
        <Tag>NAI OS {status?.appVersion ?? "…"}</Tag>
        <Tag>manifest v{status?.manifestVersion ?? "…"}</Tag>
        {Object.entries(status?.capabilities ?? {}).map(([capability, state]) => (
          <Tag key={capability} color={state.status === "ready" ? "green" : state.status === "needs-config" ? "gold" : "default"}>
            {capability}: {state.status}
          </Tag>
        ))}
      </Space>

      {status?.manifestError && (
        <Alert
          type="error"
          showIcon
          message={t("provisioning.manifest_error")}
          description={status.manifestError}
        />
      )}
      {status?.rebootRequired && (
        <Alert type="warning" showIcon message={t("provisioning.reboot")} />
      )}
      {(error || progress?.error) && (
        <Alert
          type="error"
          showIcon
          message={t("provisioning.error")}
          description={error ?? progress?.error}
        />
      )}

      {progress?.running && (
        <Card size="small" className={cs.progressCard}>
          <Space direction="vertical" style={{ width: "100%" }} size={6}>
            <Space style={{ width: "100%", justifyContent: "space-between" }}>
              <Typography.Text strong>{progress.title || progress.component || t("provisioning.running")}</Typography.Text>
              <Typography.Text type="secondary" className={cs.mono}>
                {progress.phase}
              </Typography.Text>
            </Space>
            <Progress percent={percent} status="active" showInfo={false} />
            <Typography.Text type="secondary" className={cs.mono}>
              {progress.total_bytes
                ? `${humanSize(progress.downloaded_bytes)} / ${humanSize(progress.total_bytes)}`
                : `${progress.ready}/${progress.total}`}
            </Typography.Text>
          </Space>
        </Card>
      )}

      <div className={cs.grid}>
        {groups.map(([group, components]) => (
          <Card key={group} title={group} className={cs.groupCard}>
            <Space direction="vertical" style={{ width: "100%" }} size={10}>
              {components.map((component) => {
                const manual = component.manual || Boolean(component.ui?.manual);
                const actionable =
                  !manual &&
                  component.status !== "ready" &&
                  component.applyType !== "none" &&
                  component.applyType !== "";
                return (
                  <div key={component.id} className={cs.component}>
                    <Space align="start" style={{ width: "100%", justifyContent: "space-between" }}>
                      <div className={cs.componentBody}>
                        <Space size={6} wrap>
                          <Typography.Text strong>{component.title}</Typography.Text>
                          <Tag color={KIND_COLOR[component.kind] ?? "default"}>{component.kind}</Tag>
                          <Tag color={STATUS_COLOR[component.status] ?? "default"}>{component.status}</Tag>
                          {component.sizeBytes > 0 && (
                            <Typography.Text type="secondary" className={cs.mono}>
                              {humanSize(component.sizeBytes)}
                            </Typography.Text>
                          )}
                        </Space>
                        <Typography.Paragraph type="secondary" className={cs.description}>
                          {component.description}
                        </Typography.Paragraph>
                        {component.detail && (
                          <Typography.Text type="danger" className={cs.detail}>
                            {component.detail}
                          </Typography.Text>
                        )}
                      </div>
                      <Space>
                        {manual && (component.ui?.link || component.license?.url || component.ui?.route) && (
                          <Button onClick={() => openComponent(component)}>
                            {t("provisioning.open")}
                          </Button>
                        )}
                        {manual ? (
                          component.status !== "ready" ? (
                            <Button
                              size="small"
                              disabled={busy !== null || status?.running}
                              loading={busy === component.id}
                              onClick={() => apply(component.id, true)}
                            >
                              {t("provisioning.recheck")}
                            </Button>
                          ) : null
                        ) : component.status === "ready" ? (
                          <Button
                            size="small"
                            disabled={busy !== null || status?.running}
                            onClick={() => apply(component.id, true)}
                          >
                            {t("provisioning.repair")}
                          </Button>
                        ) : actionable ? (
                          <Button
                            size="small"
                            type={component.kind === "required" ? "primary" : "default"}
                            disabled={busy !== null || status?.running}
                            loading={busy === component.id}
                            onClick={() => apply(component.id, false)}
                          >
                            {t("provisioning.install")}
                          </Button>
                        ) : null}
                      </Space>
                    </Space>
                  </div>
                );
              })}
            </Space>
          </Card>
        ))}
      </div>

      {!status?.components?.length && <Empty description={t("provisioning.no_components")} />}

      <Card title={t("provisioning.backend_title")}>
        <Space direction="vertical" style={{ width: "100%" }} size={8}>
          <Typography.Text type="secondary">{t("provisioning.backend_hint")}</Typography.Text>
          <Space wrap>
            <Input
              style={{ width: 380 }}
              value={endpoint}
              onChange={(event) => setEndpoint((event.target as HTMLInputElement).value)}
              placeholder="https://gateway.example/openai/v1"
            />
            <Input
              style={{ width: 240 }}
              value={model}
              onChange={(event) => setModel((event.target as HTMLInputElement).value)}
              placeholder={t("provisioning.model")}
            />
            <Input.Password
              style={{ width: 260 }}
              value={apiKey}
              onChange={(event) => setApiKey((event.target as HTMLInputElement).value)}
              placeholder={keyConfigured ? t("provisioning.key_configured") : t("provisioning.api_key")}
            />
          </Space>
          <Space wrap>
            <Button type="primary" loading={backendBusy} onClick={saveBackend}>
              {t("provisioning.save")}
            </Button>
            <Button loading={backendBusy} onClick={testBackend} disabled={!endpoint.trim()}>
              {t("provisioning.test")}
            </Button>
            <Button onClick={() => navigate("/agent")}>{t("provisioning.open_agent")}</Button>
            <Tag color={keyConfigured ? "green" : "default"}>
              {keyConfigured ? t("provisioning.key_configured") : t("provisioning.key_missing")}
            </Tag>
          </Space>
          {testResult && <Alert type={testModels.length ? "success" : "info"} showIcon message={testResult} />}
          {testModels.length > 0 && (
            <Space wrap size={4}>
              {testModels.slice(0, 24).map((id) => (
                <Tag key={id} className={cs.mono} onClick={() => setModel(id)} style={{ cursor: "pointer" }}>
                  {id}
                </Tag>
              ))}
            </Space>
          )}
          <Divider style={{ margin: "8px 0" }} />
          <Collapse
            size="small"
            items={[
              {
                key: "logs",
                label: t("provisioning.logs"),
                children: (
                  <pre className={cs.logs}>
                    {(status?.logs ?? []).join("\n") || t("provisioning.no_logs")}
                  </pre>
                ),
              },
            ]}
          />
        </Space>
      </Card>
    </div>
  );
}
