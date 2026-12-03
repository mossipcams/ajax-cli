import type { ToolCall, ToolContent } from "@/features/chat/session/public";

const BROWSER_TITLE_PREFIXES = [
  /^mcp__ajax_browser__/,
  /^ajax_browser\./,
  /^ajax_browser__/,
  /^MCP:\s*/i,
];

export function browserToolVerb(title: string): string | null {
  let name = title.trim();
  for (const prefix of BROWSER_TITLE_PREFIXES) {
    name = name.replace(prefix, "");
  }
  const match = name.match(/^browser_(\w+)/);
  return match ? match[1]! : null;
}

export function browserResultUrl(text: string): string | null {
  for (const line of text.split("\n")) {
    const hit = line.match(/^url:\s*(.+)$/);
    if (hit) return hit[1]!.trim();
  }
  return null;
}

export function browserResultFrameId(text: string): number | null {
  let last: number | null = null;
  for (const line of text.split("\n")) {
    const hit = line.match(/^frame:\s*(\d+)\s*$/);
    if (hit) last = Number.parseInt(hit[1]!, 10);
  }
  return last;
}

export function browserHost(url: string): string | null {
  try {
    return new URL(url).hostname;
  } catch {
    return null;
  }
}

export function taskBrowserFrameUrl(handle: string, id: number | "latest"): string {
  return `/api/tasks/${encodeURIComponent(handle)}/browser/frames/${id}`;
}

export function toolCallText(call: { content: ToolContent[] }): string {
  return call.content
    .filter((block): block is Extract<ToolContent, { type: "text" }> => block.type === "text")
    .map((block) => block.text)
    .join("\n");
}

export function browserHostFromCall(call: ToolCall): string | null {
  const fromResult = browserResultUrl(toolCallText(call));
  if (fromResult) {
    const host = browserHost(fromResult);
    if (host) return host;
  }
  for (const location of call.locations) {
    const host = browserHost(location);
    if (host) return host;
  }
  return null;
}