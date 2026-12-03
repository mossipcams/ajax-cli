import { useState } from "react";
import { updateBrowserSettings } from "@/shared/lib/api";
import { Button } from "@/shared/ui/button";
import type { Decision } from "../session/public";

interface Props {
  decision: Decision;
  connected: boolean;
  onApprove: () => void;
  onReject: () => void;
  onOpenBrowser?: () => void;
}

export default function PermissionPanel({
  decision,
  connected,
  onApprove,
  onReject,
  onOpenBrowser,
}: Props) {
  const browserHelp = decision.requestId.startsWith("ajax-browser:");
  const browserHeaded = decision.requestId.startsWith("ajax-browser:headed:");
  const [switchArmed, setSwitchArmed] = useState(false);
  const [switchPending, setSwitchPending] = useState(false);
  const [switchDone, setSwitchDone] = useState(false);
  const [switchError, setSwitchError] = useState<string | null>(null);

  async function confirmSwitch() {
    setSwitchPending(true);
    setSwitchError(null);
    try {
      await updateBrowserSettings({ mode: "headed" });
      setSwitchArmed(false);
      setSwitchDone(true);
    } catch (error) {
      setSwitchError(error instanceof Error ? error.message : String(error));
    } finally {
      setSwitchPending(false);
    }
  }

  function requestSwitch() {
    if (switchDone || switchPending || !connected) return;
    setSwitchError(null);
    if (!switchArmed) {
      setSwitchArmed(true);
      return;
    }
    void confirmSwitch();
  }

  return (
    <div className="session-decision" data-testid="session-decision" role="alert">
      <p className="session-decision-title">{decision.title}</p>
      {decision.detail ? <p className="session-decision-detail">{decision.detail}</p> : null}
      {switchArmed ? (
        <p className="session-decision-detail" data-testid="browser-headed-reload-hint">
          This will reload open tabs
        </p>
      ) : null}
      {switchError ? (
        <p className="session-decision-detail" data-testid="browser-headed-switch-error">
          {switchError}
        </p>
      ) : null}
      <div className="session-decision-actions">
        {browserHelp ? (
          <>
            <Button
              type="button"
              variant="default"
              disabled={!connected}
              onClick={() => {
                onApprove();
                onOpenBrowser?.();
              }}
            >
              Open browser
            </Button>
            <Button type="button" variant="secondary" disabled={!connected} onClick={onReject}>
              Not now
            </Button>
            {browserHeaded ? (
              <Button
                type="button"
                variant="secondary"
                disabled={!connected || switchDone || switchPending}
                data-testid="browser-headed-switch"
                onClick={requestSwitch}
              >
                {switchDone ? "Headed" : switchArmed ? "Confirm switch" : "Switch to headed"}
              </Button>
            ) : null}
          </>
        ) : (
          <>
            <Button type="button" variant="default" disabled={!connected} onClick={onApprove}>
              Approve
            </Button>
            <Button type="button" variant="secondary" disabled={!connected} onClick={onReject}>
              Reject
            </Button>
          </>
        )}
      </div>
    </div>
  );
}