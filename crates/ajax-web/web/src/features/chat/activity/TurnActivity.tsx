import { useEffect, useState } from "react";
import type { ConversationItem } from "../session/public";
import { activitySummary } from "./activitySummary";
import { currentOperation } from "./currentOperation";
import { cleanTitle } from "./presentation";
import PlanChecklist from "./PlanChecklist";
import Thought from "./Thought";
import ToolCard, { ActivityRow, shouldAutoOpenTool } from "./ToolCard";

function WorkRow({
  item,
  wasAutoOpened,
  handle,
  onOpenBrowser,
}: {
  item: ConversationItem;
  wasAutoOpened: boolean;
  handle: string;
  onOpenBrowser?: () => void;
}) {
  switch (item.kind) {
    case "thought":
      return <Thought text={item.text} />;
    case "tool":
      return (
        <ToolCard
          call={item.call}
          wasAutoOpened={wasAutoOpened}
          handle={handle}
          onOpenBrowser={onOpenBrowser}
        />
      );
    case "plan":
      return <PlanChecklist entries={item.entries} />;
    case "permission":
      return (
        <div
          className={`session-note tone-${item.resolved ? "muted" : "waiting"}`}
          data-testid="session-permission-marker"
          data-resolved={item.resolved ? "true" : "false"}
        >
          <span className="session-note-label">
            {item.resolved ? "Answered" : "Permission requested"}
          </span>
          <span className="session-note-text">{cleanTitle(item.title)}</span>
        </div>
      );
    default:
      return null;
  }
}

function toolItems(items: ConversationItem[]): ConversationItem[] {
  return items.filter((item) => item.kind === "tool");
}

function summaryTarget(items: ConversationItem[], live: boolean, expanded: boolean): string {
  if (live && !expanded) {
    return toolItems(items).length > 0 ? activitySummary(items) : currentOperation(items);
  }
  return activitySummary(items);
}

export default function TurnActivity({
  items,
  live,
  attention,
  handle = "",
  onOpenBrowser,
}: {
  items: ConversationItem[];
  live: boolean;
  attention: boolean;
  handle?: string;
  onOpenBrowser?: () => void;
}) {
  const [turnOverride, setTurnOverride] = useState<boolean | null>(null);
  const [heldOpen, setHeldOpen] = useState(false);
  const [autoOpenedIds, setAutoOpenedIds] = useState<Set<string>>(() => new Set());

  const failed = items.some((item) => item.kind === "tool" && item.call.status === "failed");
  const expanded = turnOverride ?? (failed || attention || heldOpen);

  useEffect(() => {
    if (!expanded) return;
    setAutoOpenedIds((prev) => {
      const next = new Set(prev);
      let changed = false;
      for (const item of items) {
        if (item.kind === "tool" && shouldAutoOpenTool(item.call) && item.call.content.length > 0) {
          if (!next.has(item.id)) {
            next.add(item.id);
            changed = true;
          }
        }
      }
      return changed ? next : prev;
    });
  }, [items, expanded]);

  if (attention && !heldOpen) setHeldOpen(true);
  if (items.length === 0) return null;
  const visibleItems = expanded ? items : [];

  return (
    <div
      className={`session-turn-work${failed ? " has-failure" : ""}`}
      data-testid="session-turn-work"
      data-expanded={expanded ? "true" : "false"}
      data-live={live ? "true" : undefined}
    >
      <ActivityRow
        className="session-turn-work-summary"
        data-testid="session-turn-work-summary"
        mark="⚙"
        tailChars={0}
        target={summaryTarget(items, live, expanded)}
        meta={expanded ? "⌃" : "⌄"}
        aria-expanded={expanded}
        onClick={() => {
          const next = !expanded;
          setTurnOverride(next);
        }}
      />
      {visibleItems.map((item) => (
        <WorkRow
          key={item.id}
          item={item}
          wasAutoOpened={autoOpenedIds.has(item.id)}
          handle={handle}
          onOpenBrowser={onOpenBrowser}
        />
      ))}
    </div>
  );
}
