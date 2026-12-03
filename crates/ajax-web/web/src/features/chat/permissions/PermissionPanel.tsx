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
  return (
    <div className="session-decision" data-testid="session-decision" role="alert">
      <p className="session-decision-title">{decision.title}</p>
      {decision.detail ? <p className="session-decision-detail">{decision.detail}</p> : null}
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
