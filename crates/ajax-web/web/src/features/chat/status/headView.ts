import type { TaskStatus } from "@/shared/lib/types";
import type { ChatSessionView, ConversationItem, Decision, ElicitationDecision, ToolCall } from "../session/public";
import {
  browserHost,
  browserHostFromCall,
  browserResultFrameId,
  browserResultUrl,
  browserToolVerb,
  taskBrowserFrameUrl,
  toolCallText,
} from "@/features/browser/public";

type HeadState = "decision" | "working" | "attention" | "idle";

export interface ChatTaskAttention {
  status: TaskStatus;
  explanation?: string | null;
}

interface ChatHeadBrowsing {
  frameUrl: string;
  label: string;
}

export interface ChatHeadView {
  state: HeadState;
  tone: string;
  connected: boolean;
  starting?: boolean;
  failed?: boolean;
  activityAgeMs: number;
  decision: Decision | null;
  hasActivity: boolean;
  usage: ChatSessionView["usage"]["context"];
  taskAttention: ChatTaskAttention | null;
  attentionText: string | null;
  showHeadLine: boolean;
  workingText?: string | null;
  streamBusy?: boolean;
  browsing: ChatHeadBrowsing | null;
}

const STATE_LABELS: Record<HeadState, string> = {
  decision: "Needs you",
  working: "Working",
  attention: "Needs you",
  idle: "Ready",
};

export function headStateLabel(state: HeadState, quiet: boolean): string {
  if (state === "working" && quiet) return "No recent activity";
  return STATE_LABELS[state];
}

export function headState(
  decision: Decision | null,
  elicitation: ElicitationDecision | null,
  busy: boolean,
  taskAttention: ChatTaskAttention | null,
): HeadState {
  if (decision || elicitation) return "decision";
  if (!taskAttention) return busy ? "working" : "idle";
  if (taskAttention.status === "running") return "working";
  if (taskAttention.status === "waiting" || taskAttention.status === "error") return "attention";
  return busy ? "working" : "idle";
}

export function headTone(state: HeadState, taskAttention: ChatTaskAttention | null): string {
  if (state === "decision") return "waiting";
  if (state === "working") return "running";
  if (state === "attention") return taskAttention?.status === "error" ? "error" : "waiting";
  return "idle";
}

export function isTaskLevelAttention(
  state: HeadState,
  taskAttention: ChatTaskAttention | null,
  decision: Decision | null,
): boolean {
  if (state !== "attention" || !taskAttention || decision) return false;
  return taskAttention.status === "waiting" || taskAttention.status === "error";
}

function attentionText(taskAttention: ChatTaskAttention): string {
  return (
    taskAttention.explanation?.trim() ||
    (taskAttention.status === "error" ? "The task reported an error." : "Waiting for you.")
  );
}

function toolCalls(items: ConversationItem[]): ToolCall[] {
  return items.flatMap((item) => (item.kind === "tool" ? [item.call] : []));
}

export function latestInProgressBrowserTool(items: ConversationItem[]): ToolCall | null {
  const active = toolCalls(items).filter(
    (call) => call.status === "pending" || call.status === "in_progress",
  );
  const latest = active.at(-1);
  if (!latest || !browserToolVerb(latest.title)) return null;
  return latest;
}

export function latestCompletedBrowserFrameId(items: ConversationItem[]): number | "latest" {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item?.kind !== "tool") continue;
    const call = item.call;
    if (call.status !== "completed" && call.status !== "failed") continue;
    if (!browserToolVerb(call.title)) continue;
    const frameId = browserResultFrameId(toolCallText(call));
    if (frameId !== null) return frameId;
  }
  return "latest";
}

function latestBrowserHostFromUrl(items: ConversationItem[]): string | null {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item?.kind !== "tool") continue;
    const call = item.call;
    if (!browserToolVerb(call.title)) continue;
    const url = browserResultUrl(toolCallText(call));
    if (!url) continue;
    const host = browserHost(url);
    if (host) return host;
  }
  return null;
}

export function buildBrowsingRow(
  handle: string,
  items: ConversationItem[],
): ChatHeadBrowsing | null {
  const active = latestInProgressBrowserTool(items);
  if (!active) return null;
  const host = browserHostFromCall(active) ?? latestBrowserHostFromUrl(items);
  const frameId = latestCompletedBrowserFrameId(items);
  return {
    frameUrl: taskBrowserFrameUrl(handle, frameId),
    label: host ? `Browsing ${host}…` : "Browsing…",
  };
}

export function buildHeadView(input: {
  session: ChatSessionView;
  taskAttention: ChatTaskAttention | null;
  hasActivity: boolean;
  activityAgeMs: number;
  connected: boolean;
  starting?: boolean;
  failed?: boolean;
  handle?: string;
}): ChatHeadView {
  const {
    session,
    taskAttention,
    hasActivity,
    activityAgeMs,
    connected,
    starting = false,
    failed = false,
    handle,
  } = input;
  const decision = session.permission.decision;
  const elicitation = session.elicitation.decision;
  const state = headState(
    decision,
    elicitation,
    session.turn.busy,
    taskAttention,
  );
  const tone = headTone(state, taskAttention);
  const taskLevel = isTaskLevelAttention(state, taskAttention, decision);
  const workingText =
    state === "working" && taskAttention?.explanation?.trim() ? taskAttention.explanation.trim() : null;
  return {
    state,
    tone,
    connected,
    starting,
    failed,
    activityAgeMs: state === "working" ? activityAgeMs : 0,
    decision,
    hasActivity,
    usage: session.usage.context,
    taskAttention: taskLevel ? taskAttention : null,
    attentionText: taskLevel && taskAttention ? attentionText(taskAttention) : null,
    showHeadLine: !taskLevel || !connected,
    workingText,
    streamBusy: session.turn.busy,
    browsing: handle ? buildBrowsingRow(handle, session.conversation) : null,
  };
}
