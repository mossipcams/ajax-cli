import { useEffect, useRef, useState } from "react";
import { useHealthQuery } from "@/shared/hooks/useHealthQuery";
import { useVersionQuery } from "@/shared/hooks/useVersionQuery";
import {
  buildDiagnosticsReport,
  summarizeDiagnosticChecks,
  type DiagnosticCheckSummary,
} from "./diagnostics";
import { restartServer, waitForServerRestart } from "@/shared/lib/api";
import { copyText } from "@/shared/lib/clipboard";
import { CONFIRM_TIMEOUT_MS } from "@/shared/lib/polling";
import { readAppVersion } from "@/shared/lib/telemetry";
import {
  readOrchestrationChatEnabled,
  writeOrchestrationChatEnabled,
} from "./orchestrationChatPreference";
import { Button } from "@/shared/ui/button";
import AgentSignIn from "./AgentSignIn";
import StableUpdates from "./StableUpdates";
import {
  runPushNotificationTest,
  enablePushNotifications,
  disablePushNotifications,
  getPushSubscriptionStatus,
  type PushSubscriptionStatus,
} from "./pushTest";

interface Props {
  detailHandle?: string | null;
  onResult?: (message: string, output: string | null | undefined, isError: boolean) => void;
  onRestarted?: () => void;
  onBack?: () => void;
}

const HEALTH_STAGE_LABELS = {
  create: "Create task",
  agent_start: "Agent start",
  open: "Open chat",
} as const;

function formatSeconds(ms: number | null): string {
  return ms == null ? "—" : `${(ms / 1000).toFixed(1)}s`;
}

export default function SettingsView({
  detailHandle = null,
  onResult,
  onRestarted,
  onBack,
}: Props) {
  const [diagnosticChecks, setDiagnosticChecks] = useState<DiagnosticCheckSummary[] | null>(null);
  const [diagnosticReportJson, setDiagnosticReportJson] = useState<string | null>(null);
  const [pushTestStatus, setPushTestStatus] = useState<string | null>(null);
  const [pushSubscriptionStatus, setPushSubscriptionStatus] =
    useState<PushSubscriptionStatus>("disabled");
  const [testingPush, setTestingPush] = useState(false);
  const [orchestrationChat, setOrchestrationChat] = useState(readOrchestrationChatEnabled);
  const [confirmingRestart, setConfirmingRestart] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const diagnosticsLatchRef = useRef(false);
  const restartConfirmTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const { data: versionInfo } = useVersionQuery();
  const { data: healthData, isError: healthFailed } = useHealthQuery();

  async function refreshPushSubscriptionStatus() {
    setPushSubscriptionStatus(await getPushSubscriptionStatus());
  }

  useEffect(() => {
    let cancelled = false;
    void getPushSubscriptionStatus().then((status) => {
      if (!cancelled) {
        setPushSubscriptionStatus(status);
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    return () => {
      if (restartConfirmTimerRef.current) clearTimeout(restartConfirmTimerRef.current);
    };
  }, []);

  async function copyDiagnostics() {
    if (diagnosticsLatchRef.current) return;
    diagnosticsLatchRef.current = true;
    try {
      const report = await buildDiagnosticsReport(detailHandle);
      const reportJson = JSON.stringify(report, null, 2);
      setDiagnosticChecks(summarizeDiagnosticChecks(report.checks));
      setDiagnosticReportJson(reportJson);
      const copied = await copyText(reportJson);
      onResult?.(copied ? "Diagnostics copied" : "Diagnostics ready to copy", null, false);
    } finally {
      diagnosticsLatchRef.current = false;
    }
  }

  async function togglePush(enabled: boolean) {
    setTestingPush(true);
    setPushTestStatus(null);
    const result = enabled
      ? await enablePushNotifications(setPushTestStatus)
      : await disablePushNotifications(setPushTestStatus);
    setTestingPush(false);
    setPushTestStatus(
      result.ok
        ? enabled
          ? "Push notifications enabled."
          : "Push notifications disabled."
        : result.error,
    );
    if (result.ok) {
      await refreshPushSubscriptionStatus();
    }
  }

  async function testPushNotification() {
    setTestingPush(true);
    setPushTestStatus(null);
    const result = await runPushNotificationTest(setPushTestStatus);
    setTestingPush(false);
    if (result.ok) {
      setPushTestStatus("Push notification scheduled.");
      return;
    }
    setPushTestStatus(result.error);
  }

  const appVersion = readAppVersion() ?? "—";
  const serverVersion = versionInfo?.version;
  const appIsStale =
    appVersion !== "—" &&
    serverVersion != null &&
    serverVersion !== "" &&
    appVersion !== serverVersion;

  async function beginRestart() {
    if (!confirmingRestart) {
      if (restartConfirmTimerRef.current) clearTimeout(restartConfirmTimerRef.current);
      setConfirmingRestart(true);
      restartConfirmTimerRef.current = setTimeout(() => setConfirmingRestart(false), CONFIRM_TIMEOUT_MS);
      return;
    }
    if (restartConfirmTimerRef.current) clearTimeout(restartConfirmTimerRef.current);
    setConfirmingRestart(false);
    setRestarting(true);
    try {
      await restartServer();
    } catch (error) {
      setRestarting(false);
      onResult?.(error instanceof Error ? error.message : "Restart failed", null, true);
      return;
    }
    const restarted = await waitForServerRestart({
      previousVersion: versionInfo?.version ?? null,
    });
    setRestarting(false);
    if (restarted) {
      onRestarted?.();
      return;
    }
    onResult?.("Restart did not finish in time", null, true);
  }

  return (
    <section className="settings-view" aria-labelledby="settings-heading">
      <div className="settings-header">
        <Button type="button" variant="secondary" className="settings-back" onClick={() => onBack?.()}>
          Back
        </Button>
        <h2 id="settings-heading">Settings</h2>
      </div>

      <div className="settings-section" data-testid="health-settings">
        <h3>Health</h3>
        {healthData ? (
          <>
            {healthData.report.stages.map((stage) => (
              <p
                key={stage.name}
                className="settings-note"
                data-testid={`health-stage-${stage.name}`}
                data-over-budget={stage.unhealthy ? "true" : undefined}
              >
                {HEALTH_STAGE_LABELS[stage.name]} — last {formatSeconds(stage.last_ms)}, p95{" "}
                {formatSeconds(stage.p95_ms)}, budget {formatSeconds(stage.budget_ms)}
                {stage.reason ? ` — ${stage.reason}` : ""}
              </p>
            ))}
            <p className="settings-note" data-testid="health-rtt">
              Server round trip {healthData.rttMs} ms
            </p>
          </>
        ) : healthFailed ? (
          <p className="settings-note">Health unavailable</p>
        ) : (
          <p className="settings-note">Checking…</p>
        )}
      </div>

      <AgentSignIn />

      <div className="settings-section" data-testid="ajax-web-session-settings">
        <h3>Ajax web session</h3>
        <p className="settings-note">
          Chat-first orchestration session with inline artifacts. Use Ajax terminal in task details
          to switch a task to the embedded terminal view.
        </p>
        <label className="settings-toggle" htmlFor="orchestration-chat-toggle">
          <input
            id="orchestration-chat-toggle"
            data-testid="orchestration-chat-toggle"
            type="checkbox"
            aria-describedby="orchestration-chat-description"
            checked={orchestrationChat}
            onChange={(event) => {
              const enabled = event.target.checked;
              setOrchestrationChat(enabled);
              writeOrchestrationChatEnabled(enabled);
            }}
          />
          Orchestration chat session
        </label>
        <p id="orchestration-chat-description" className="settings-note">
          Supported agents run with full tool access and without approval prompts.
        </p>
      </div>

      <div className="settings-section" data-testid="notifications-settings">
        <h3>Notifications</h3>
        {pushSubscriptionStatus === "unavailable" ? (
          <p className="settings-note" data-testid="push-subscription-status">
            Push notifications are unavailable in this browser.
          </p>
        ) : null}
        <div className="settings-note">
          <label className="settings-toggle" htmlFor="push-notifications-toggle">
            <input
              id="push-notifications-toggle"
              data-testid="push-notifications-toggle"
              type="checkbox"
              checked={pushSubscriptionStatus === "enabled"}
              disabled={testingPush}
              onChange={(event) => {
                void togglePush(event.target.checked);
              }}
            />
            Push notifications
          </label>
        </div>
        <Button
          type="button"
          variant="secondary"
          disabled={testingPush}
          onClick={testPushNotification}
        >
          Test push notification
        </Button>
        {pushTestStatus ? <p className="settings-status">{pushTestStatus}</p> : null}
      </div>

      <StableUpdates restartsThisInstance={versionInfo?.profile === "stable"} onResult={onResult} />

      <div className="settings-section" data-testid="dev-settings">
        <h3>Diagnostics</h3>
        <p className="settings-note">App version {appVersion}</p>
        <p className="settings-note" data-testid="server-version">
          Server version {serverVersion ?? "—"}
        </p>
        {appIsStale ? (
          <p className="settings-note" role="alert" data-testid="app-version-stale-warning">
            App is stale — reload to get the latest build.
          </p>
        ) : null}
        <Button type="button" variant="secondary" onClick={copyDiagnostics}>
          Copy diagnostics report
        </Button>
        <Button
          type="button"
          variant="secondary"
          disabled={restarting}
          onClick={() => void beginRestart()}
        >
          {confirmingRestart ? "Tap again to restart" : "Restart Ajax web"}
        </Button>
        {diagnosticChecks ? (
          <dl className="settings-debug" data-testid="diagnostics-checks">
            {diagnosticChecks.map((check) => (
              <div key={check.name}>
                <dt>{check.name}</dt>
                <dd>{check.detail}</dd>
              </div>
            ))}
          </dl>
        ) : null}
        {diagnosticReportJson ? (
          <details data-testid="diagnostics-report">
            <summary>Show report</summary>
            <pre className="settings-status">{diagnosticReportJson}</pre>
          </details>
        ) : null}
      </div>
    </section>
  );
}
