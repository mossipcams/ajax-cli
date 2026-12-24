import { useEffect, useEffectEvent, useRef, useState } from "react";
import { fetchUpdateOverview, startUpdate } from "@/shared/lib/api";
import { CONFIRM_TIMEOUT_MS, UPDATE_POLL_MS, UPDATE_TIMEOUT_MS } from "@/shared/lib/polling";
import { reloadCockpitDocument } from "@/shared/lib/reloadCockpitDocument";
import type {
  InstalledBuild,
  UpdateChannel,
  UpdateOverview,
  UpdatePhase,
  UpdateStatus,
} from "@/shared/lib/types";
import { Button } from "@/shared/ui/button";

interface Props {
  restartsThisInstance: boolean;
  onResult?: (message: string, output: string | null | undefined, isError: boolean) => void;
}

const ACTIVE_PHASES: UpdatePhase[] = [
  "checking",
  "downloading",
  "verifying",
  "installing",
  "restarting",
  "rolling_back",
];

const PHASE_LABELS: Record<UpdatePhase, string> = {
  idle: "",
  checking: "Checking…",
  downloading: "Downloading…",
  verifying: "Verifying checksum…",
  installing: "Installing…",
  restarting: "Restarting stable Cockpit…",
  rolling_back: "Rolling back…",
  succeeded: "Updated",
  failed: "Update failed",
  rolled_back: "Rolled back",
};

function formatBuild(build: InstalledBuild): string {
  const commit = build.commit ? ` ${build.commit.slice(0, 12)}` : "";
  return `${build.version} (${build.channel}${commit})`;
}

function isActive(status: UpdateStatus): boolean {
  return ACTIVE_PHASES.includes(status.phase);
}

export default function StableUpdates({ restartsThisInstance, onResult }: Props) {
  const [overview, setOverview] = useState<UpdateOverview | null>(null);
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [confirming, setConfirming] = useState<UpdateChannel | null>(null);
  const [running, setRunning] = useState(false);
  const confirmTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mounted = useRef(true);

  async function follow() {
    setRunning(true);
    const deadline = Date.now() + UPDATE_TIMEOUT_MS;
    while (mounted.current && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, UPDATE_POLL_MS));
      let next: UpdateOverview;
      try {
        next = await fetchUpdateOverview();
      } catch {
        continue;
      }
      if (!mounted.current) return;
      setOverview(next);
      setStatus(next.status);
      if (isActive(next.status)) continue;
      setRunning(false);
      const message = next.status.message ?? PHASE_LABELS[next.status.phase];
      if (next.status.phase === "succeeded") {
        if (restartsThisInstance) {
          reloadCockpitDocument();
          return;
        }
        onResult?.(message, null, false);
      } else {
        onResult?.(message, null, true);
      }
      return;
    }
    if (mounted.current) {
      setRunning(false);
      onResult?.("Update did not finish in time", null, true);
    }
  }

  const resumeInProgress = useEffectEvent((next: UpdateOverview) => {
    setOverview(next);
    setStatus(next.status);
    if (isActive(next.status)) void follow();
  });

  useEffect(() => {
    mounted.current = true;
    void fetchUpdateOverview()
      .then((next) => {
        if (mounted.current) resumeInProgress(next);
      })
      .catch(() => {});
    return () => {
      mounted.current = false;
      if (confirmTimer.current) clearTimeout(confirmTimer.current);
    };
  }, []);

  async function begin(channel: UpdateChannel) {
    if (confirming !== channel) {
      if (confirmTimer.current) clearTimeout(confirmTimer.current);
      setConfirming(channel);
      confirmTimer.current = setTimeout(() => setConfirming(null), CONFIRM_TIMEOUT_MS);
      return;
    }
    if (confirmTimer.current) clearTimeout(confirmTimer.current);
    setConfirming(null);
    setRunning(true);
    setStatus({ phase: "checking", channel, message: null });
    try {
      await startUpdate(channel);
    } catch (error) {
      setRunning(false);
      setStatus(null);
      onResult?.(error instanceof Error ? error.message : "Update failed to start", null, true);
      return;
    }
    await follow();
  }

  if (!overview?.installed) return null;

  const available = overview.available;
  const statusLine =
    status && status.phase !== "idle"
      ? [PHASE_LABELS[status.phase], status.message].filter(Boolean).join(" — ")
      : null;

  return (
    <div className="settings-section" data-testid="stable-cockpit-settings">
      <h3>Stable Cockpit</h3>
      <dl className="settings-debug" data-testid="stable-versions">
        <div>
          <dt>Installed</dt>
          <dd data-testid="stable-installed">{formatBuild(overview.installed)}</dd>
        </div>
        <div>
          <dt>Latest release</dt>
          <dd data-testid="stable-available">
            {available ? available.version : overview.check_error ? "Check failed" : "—"}
          </dd>
        </div>
      </dl>
      {overview.update_available && available ? (
        <Button
          type="button"
          variant="secondary"
          disabled={running}
          onClick={() => void begin("release")}
        >
          {confirming === "release" ? "Tap to confirm" : `Update to ${available.version}`}
        </Button>
      ) : null}
      <p className="settings-note">
        {restartsThisInstance
          ? "Test in Stable installs the latest main build and restarts this Cockpit."
          : "Test in Stable installs the latest main build into stable Cockpit on port 8787."}
      </p>
      <Button type="button" variant="secondary" disabled={running} onClick={() => void begin("dev")}>
        {confirming === "dev" ? "Tap to confirm" : "Test in Stable"}
      </Button>
      {statusLine ? (
        <p className="settings-status" role="status" data-testid="stable-update-status">
          {statusLine}
        </p>
      ) : null}
    </div>
  );
}
