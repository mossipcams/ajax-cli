import type { ConversationItem, PlanEntry } from "./model";

export function toolCount(items: ConversationItem[]): number {
  return items.reduce((n, item) => (item.kind === "tool" ? n + 1 : n), 0);
}

export function activePlanStep(plan: PlanEntry[]): string | null {
  return plan.find((entry) => entry.status === "in_progress")?.content ?? null;
}

export function thoughtSnippet(text: string, maxLen = 120): string {
  const line = text.replace(/\s+/g, " ").trim();
  if (line.length <= maxLen) return line;
  const cut = line.lastIndexOf(" ", maxLen - 1);
  const end = cut > 0 ? cut : maxLen - 1;
  return `${line.slice(0, end)}…`;
}
