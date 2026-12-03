import { useRef, useState } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { useSwipePageTransition } from "@/shared/hooks/useSwipePageTransition";
import TaskWorkspaceHeader from "@/features/task-workspace/TaskWorkspaceHeader";
import BrowserPane, { type BrowserConnectionStatus, type BrowserTabInfo } from "./BrowserPane";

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

export default function TaskBrowserView({
  detail,
  onBack,
  onOpenDetails,
  detailsOpen = false,
  detailsPanelId,
}: TaskBrowserViewProps) {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const rootRef = useRef<HTMLDivElement | null>(null);
  const onBackRef = useRef(onBack);
  onBackRef.current = onBack;
  const { swiping, style, commit } = useSwipePageTransition(rootRef, {
    onRight: () => onBackRef.current?.(),
  });

  const host = activeTabHost(tabs);
  const liveDot = status === "connected" && tabs.length > 0;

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
          handle={detail.qualified_handle}
          onTabsChange={setTabs}
          onStatusChange={setStatus}
        />
      </section>

      <section
        className="browser-interact-strip"
        data-testid="browser-interact-strip"
        aria-live="polite"
      >
        <span
          className={`status-dot tone-running${liveDot ? " is-live" : ""}`}
          data-testid="browser-strip-dot"
          aria-hidden="true"
        />
        <span className="browser-interact-strip-label" data-testid="browser-strip-label">
          Agent driving{host ? ` · ${host}` : ""}
        </span>
        {tabs.length > 1 ? (
          <span className="browser-interact-strip-tabs" data-testid="browser-strip-tab-count">
            {tabs.length} tabs
          </span>
        ) : null}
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