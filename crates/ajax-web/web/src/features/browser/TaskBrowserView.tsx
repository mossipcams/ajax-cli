import { useRef, useState } from "react";
import type { BrowserTaskDetail } from "@/shared/lib/types";
import { useSwipePageTransition } from "@/shared/hooks/useSwipePageTransition";
import BrowserPane, {
  type BrowserConnectionStatus,
  type BrowserLockHolder,
  type BrowserTabInfo,
} from "./BrowserPane";
import BrowserToolbar, { browserStripState } from "./BrowserToolbar";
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
  const agentDriving = lockHolder.kind === "agent";
  const activeTabId = tabs.find((tab) => tab.active)?.id ?? tabs[0]?.id ?? "";

  return (
    <div
      ref={rootRef}
      className={`browser-workspace task-detail${swiping ? " is-diff-swiping" : ""}`}
      data-testid="task-detail"
      {...(detailsOpen ? { "data-task-details-open": "" } : {})}
      style={style}
    >
      <div className="browser-safe-top" aria-hidden="true" />
      <section className="browser-pane-host">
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
      <BrowserToolbar
        variant="task"
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={() => commit("right")}
        stripLabel={stripLabel}
        dotClass={dotClass}
        agentDriving={agentDriving}
        tabs={tabs}
        activeTabId={activeTabId}
        onOpenDetails={onOpenDetails}
        detailsOpen={detailsOpen}
        detailsPanelId={detailsPanelId}
      />
    </div>
  );
}