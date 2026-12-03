import type { ReactNode } from "react";
import type { ChatSessionView } from "../session/public";
import LiveHead from "./LiveHead";
import { buildHeadView, type ChatTaskAttention } from "./headView";

interface Props {
  view: ChatSessionView;
  handle: string;
  taskAttention: ChatTaskAttention | null;
  activityAgeMs: number;
  connected: boolean;
  starting?: boolean;
  failed?: boolean;
  permission?: ReactNode;
  actions?: ReactNode;
  onStop: () => void;
  stopping?: boolean;
  onOpenBrowser?: () => void;
}

export default function ChatLiveHead({
  view,
  handle,
  taskAttention,
  activityAgeMs,
  connected,
  starting = false,
  failed = false,
  permission = null,
  actions = null,
  onStop,
  stopping = false,
  onOpenBrowser,
}: Props) {
  const hasActivity = (() => {
    for (let i = view.conversation.length - 1; i >= 0; i -= 1) {
      const item = view.conversation[i];
      if (item.kind === "prose" && item.role === "user") return false;
      if (item.kind === "tool" || item.kind === "plan" || item.kind === "thought") return true;
    }
    return false;
  })();
  const headView = buildHeadView({
    session: view,
    taskAttention,
    hasActivity,
    activityAgeMs,
    connected,
    starting,
    failed,
    handle,
  });

  return (
    <LiveHead
      view={headView}
      permission={permission}
      actions={actions}
      onStop={onStop}
      stopping={stopping}
      onOpenBrowser={onOpenBrowser}
    />
  );
}
