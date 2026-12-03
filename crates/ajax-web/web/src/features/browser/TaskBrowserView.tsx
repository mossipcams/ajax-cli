import { useRef, useState } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { useSwipePageTransition } from "@/shared/hooks/useSwipePageTransition";
import TaskWorkspaceHeader from "@/features/task-workspace/TaskWorkspaceHeader";
import BrowserPane, {
  type BrowserConnectionStatus,
  type BrowserLockHolder,
  type BrowserTabInfo,
} from "./BrowserPane";
import BrowserInteractStrip, { browserStripState } from "./BrowserInteractStrip";
import type { BrowserConnection } from "./browserConnection";

interface TaskBrowserViewProps {
  detail: BrowserTaskDetail;
  onBack?: () => void;
  onOpenDetails?: () => void;
  detailsOpen?: boolean;
  detailsPanelId?: string;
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
  const { driving, stripLabel, dotClass } = browserStripState(lockHolder, handle, status, tabs);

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

      <BrowserInteractStrip
        stripLabel={stripLabel}
        dotClass={dotClass}
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        tabs={tabs}
        activeTabId={activeTabId}
      />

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