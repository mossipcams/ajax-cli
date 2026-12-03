import { useRef, useState } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { useSwipePageTransition } from "@/shared/hooks/useSwipePageTransition";
import { Button } from "@/shared/ui/button";
import TaskWorkspaceHeader from "@/features/task-workspace/TaskWorkspaceHeader";
import BrowserPane, {
  type BrowserConnectionStatus,
  type BrowserLockHolder,
  type BrowserTabInfo,
} from "./BrowserPane";
import type { BrowserConnection } from "./browserConnection";

interface TaskBrowserViewProps {
  detail: BrowserTaskDetail;
  onBack?: () => void;
  onOpenDetails?: () => void;
  detailsOpen?: boolean;
  detailsPanelId?: string;
}

function activeTabHost(tabs: BrowserTabInfo[]): string | null {
  const active = tabs.find((tab) => tab.active) ?? tabs[0];
  if (!active?.url) return null;
  try {
    return new URL(active.url).host;
  } catch {
    return active.url;
  }
}

function tabOptionLabel(tab: BrowserTabInfo): string {
  if (tab.title?.trim()) return tab.title.trim();
  try {
    return new URL(tab.url).host;
  } catch {
    return tab.url;
  }
}

export default function TaskBrowserView({
  detail,
  onBack,
  onOpenDetails,
  detailsOpen = false,
  detailsPanelId,
}: TaskBrowserViewProps) {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const [lockHolder, setLockHolder] = useState<BrowserLockHolder>({ kind: "agent" });
  const controlRef = useRef<BrowserConnection | null>(null);
  const keyboardInputRef = useRef<HTMLInputElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const onBackRef = useRef(onBack);
  onBackRef.current = onBack;
  const { swiping, style, commit } = useSwipePageTransition(rootRef, {
    onRight: () => onBackRef.current?.(),
  });

  const handle = detail.qualified_handle;
  const host = activeTabHost(tabs);
  const driving = lockHolder.kind === "user" && lockHolder.handle === handle;
  const otherDriving = lockHolder.kind === "user" && lockHolder.handle !== handle;
  const agentDriving = lockHolder.kind === "agent";
  const liveDot = status === "connected" && tabs.length > 0 && (agentDriving || driving);
  const dotClass = driving || otherDriving ? "status-dot tone-muted" : `status-dot tone-running${liveDot ? " is-live" : ""}`;

  let stripLabel: string;
  if (driving) {
    stripLabel = "You're driving";
  } else if (otherDriving) {
    stripLabel = `${lockHolder.handle} is driving`;
  } else {
    stripLabel = `Agent driving${host ? ` · ${host}` : ""}`;
  }

  const activeTabId = tabs.find((tab) => tab.active)?.id ?? tabs[0]?.id ?? "";

  return (
    <div
      ref={rootRef}
      className={`task-detail${swiping ? " is-diff-swiping" : ""}`}
      data-testid="task-detail"
      {...(detailsOpen ? { "data-task-details-open": "" } : {})}
      style={style}
    >
      <TaskWorkspaceHeader
        detail={detail}
        onBack={() => commit("right")}
        onOpenDetails={onOpenDetails}
        detailsOpen={detailsOpen}
        detailsPanelId={detailsPanelId}
      />

      <section>
        <BrowserPane
          handle={handle}
          onTabsChange={setTabs}
          onStatusChange={setStatus}
          onLockChange={setLockHolder}
          controlRef={controlRef}
          keyboardInputRef={keyboardInputRef}
          driving={driving}
        />
      </section>

      <section
        className="browser-interact-strip"
        data-testid="browser-interact-strip"
        aria-live="polite"
      >
        <span className={dotClass} data-testid="browser-strip-dot" aria-hidden="true" />
        <span className="browser-interact-strip-label" data-testid="browser-strip-label">
          {stripLabel}
        </span>
        {tabs.length > 1 ? (
          <select
            className="browser-tab-select"
            data-testid="browser-tab-select"
            value={activeTabId}
            disabled={!driving}
            onChange={(event) => controlRef.current?.switchTab(event.target.value)}
            aria-label="Browser tab"
          >
            {tabs.map((tab) => (
              <option key={tab.id} value={tab.id}>
                {tabOptionLabel(tab)}
              </option>
            ))}
          </select>
        ) : null}
        {driving ? (
          <Button
            type="button"
            variant="secondary"
            className="browser-strip-action"
            data-testid="browser-keyboard"
            onClick={() => keyboardInputRef.current?.focus()}
          >
            Keyboard
          </Button>
        ) : null}
        {driving ? (
          <Button
            type="button"
            variant="secondary"
            className="browser-strip-action"
            data-testid="browser-release"
            onClick={() => controlRef.current?.release()}
          >
            Release
          </Button>
        ) : (
          <Button
            type="button"
            variant="secondary"
            className="browser-strip-action"
            data-testid="browser-take-over"
            onClick={() => controlRef.current?.take()}
          >
            Take over
          </Button>
        )}
      </section>

      {onOpenDetails ? (
        <div className="task-meta-chrome">
          <div className="meta-details">
            <button
              type="button"
              className="meta-details-trigger"
              data-testid="task-meta-details-trigger"
              aria-expanded={detailsOpen}
              {...(detailsPanelId ? { "aria-controls": detailsPanelId } : {})}
              onClick={onOpenDetails}
            >
              Task details
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}