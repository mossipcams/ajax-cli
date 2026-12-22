import { parseLiveConfigOptions } from "@/shared/lib/liveSessionConfig";
import { parseLiveAvailableCommands } from "@/shared/lib/liveSessionCommands";
import { parseLivePromptCapabilities } from "@/shared/lib/liveSessionPromptCapabilities";
import {
  parseOutputContentBlocks,
  parseToolContentList,
} from "@/shared/lib/liveSessionOutputContent";
import {
  SESSION_PROTOCOL_VERSION,
  type ParsedServerFrame,
  type SessionTranscriptEvent,
  type WebSessionServerEvent,
} from "./contracts";
import type { TranscriptPage } from "./fetchEarlier";

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object";
}

function isCursor(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function nullableField<K extends string>(key: K, value: unknown): Partial<Record<K, string | null>> {
  if (value !== null && typeof value !== "string") return {};
  return { [key]: value } as Partial<Record<K, string | null>>;
}

function parseOptional<T>(value: unknown, parse: (candidate: unknown) => T | null) {
  return value === undefined ? undefined : parse(value);
}

function parseCursorField(value: unknown): number | null | undefined {
  if (value === undefined) return undefined;
  return isCursor(value) ? value : null;
}

function parseTranscriptError(value: unknown): string | undefined | null {
  if (value === undefined || value === null) return undefined;
  return typeof value === "string" ? value : null;
}

function isPlanEntry(entry: unknown): entry is { content: string; status: string } {
  return isRecord(entry) && typeof entry.content === "string" && typeof entry.status === "string";
}

function parsePayload(payload: Record<string, unknown>): WebSessionServerEvent | null {
  switch (payload.type) {
    case "ready":
      return {
        type: "ready",
        ...(typeof payload.model === "string" ? { model: payload.model } : {}),
        ...(typeof payload.busy === "boolean" ? { busy: payload.busy } : {}),
      };
    case "message": {
      const contentBlocks = parseOutputContentBlocks(payload.contentBlocks);
      const text = typeof payload.text === "string" ? payload.text : "";
      if (!text && contentBlocks.length === 0) return null;
      if (typeof payload.role !== "string") return null;
      return {
        type: "message",
        role: payload.role,
        text,
        ...(contentBlocks.length ? { contentBlocks } : {}),
        ...(typeof payload.itemId === "string" ? { itemId: payload.itemId } : {}),
        ...(typeof payload.messageId === "string" ? { messageId: payload.messageId } : {}),
        ...(typeof payload.atMs === "number" && Number.isFinite(payload.atMs)
          ? { atMs: payload.atMs }
          : {}),
      };
    }
    case "prompt_accepted":
      if (typeof payload.clientMessageId !== "string") return null;
      return { type: "prompt_accepted", clientMessageId: payload.clientMessageId };
    case "artifact":
      if (typeof payload.kind !== "string") return null;
      return {
        type: "artifact",
        kind: payload.kind,
        ...nullableField("title", payload.title),
        ...nullableField("body", payload.body),
      };
    case "tool_call": {
      if (
        typeof payload.callId !== "string" ||
        typeof payload.title !== "string" ||
        typeof payload.kind !== "string" ||
        typeof payload.status !== "string"
      ) {
        return null;
      }
      return {
        type: "tool_call",
        callId: payload.callId,
        title: payload.title,
        kind: payload.kind,
        status: payload.status,
        ...(Array.isArray(payload.locations)
          ? { locations: payload.locations.filter((l): l is string => typeof l === "string") }
          : {}),
        ...(Array.isArray(payload.content)
          ? { content: parseToolContentList(payload.content) }
          : {}),
      };
    }
    case "plan": {
      if (!Array.isArray(payload.entries)) return null;
      const entries = payload.entries.filter(isPlanEntry);
      if (entries.length !== payload.entries.length) return null;
      return { type: "plan", entries };
    }
    case "usage_reset":
      return { type: "usage_reset" };
    case "usage":
      if (typeof payload.used !== "number" || typeof payload.size !== "number") return null;
      return { type: "usage", used: payload.used, size: payload.size };
    case "permission_request":
      if (typeof payload.requestId !== "string") return null;
      return {
        type: "permission_request",
        requestId: payload.requestId,
        ...nullableField("title", payload.title),
        ...nullableField("detail", payload.detail),
      };
    case "permission_resolved":
      if (typeof payload.requestId !== "string" || typeof payload.approved !== "boolean") {
        return null;
      }
      return {
        type: "permission_resolved",
        requestId: payload.requestId,
        approved: payload.approved,
      };
    case "elicitation_request":
      if (typeof payload.requestId !== "string" || typeof payload.message !== "string") {
        return null;
      }
      return {
        type: "elicitation_request",
        requestId: payload.requestId,
        message: payload.message,
        schema: payload.schema,
      };
    case "elicitation_resolved":
      if (typeof payload.requestId !== "string" || typeof payload.action !== "string") {
        return null;
      }
      return {
        type: "elicitation_resolved",
        requestId: payload.requestId,
        action: payload.action,
      };
    case "turn_end":
      return {
        type: "turn_end",
        ...nullableField("stopReason", payload.stopReason),
      };
    case "error":
      if (typeof payload.message !== "string") return null;
      return { type: "error", message: payload.message };
    default:
      return null;
  }
}

function parseEventFrame(payload: Record<string, unknown>): SessionTranscriptEvent | null {
  if (payload.type !== "event" || payload.protocolVersion !== SESSION_PROTOCOL_VERSION) return null;
  if (!isCursor(payload.cursor) || !isRecord(payload.payload)) return null;
  const event = parsePayload(payload.payload);
  return event ? { cursor: payload.cursor, event } : null;
}

function parseEventList(values: unknown[], from: number, to = Number.POSITIVE_INFINITY) {
  const events: SessionTranscriptEvent[] = [];
  let previousCursor = -1;
  for (const value of values) {
    if (!isRecord(value)) return null;
    const parsed = parseEventFrame(value);
    if (!parsed || parsed.cursor <= previousCursor || parsed.cursor < from) return null;
    if (parsed.cursor >= to) return null;
    previousCursor = parsed.cursor;
    events.push(parsed);
  }
  return events;
}

export function parseTranscriptPage(payload: unknown): TranscriptPage | null {
  if (!isRecord(payload) || Array.isArray(payload)) return null;
  if (payload.protocolVersion !== SESSION_PROTOCOL_VERSION) return null;
  if (!Array.isArray(payload.events) || !isCursor(payload.from) || !isCursor(payload.floor)) {
    return null;
  }
  if (payload.floor > payload.from) return null;
  const events = parseEventList(payload.events, payload.from);
  return events ? { events, from: payload.from, floor: payload.floor } : null;
}

function parseSnapshotTranscript(payload: Record<string, unknown>, snapshotCursor: number) {
  const transcript = payload.transcript;
  if (transcript === undefined) return undefined;
  return Array.isArray(transcript) ? parseEventList(transcript, 0, snapshotCursor) : null;
}

function parsePendingPermission(value: unknown) {
  if (!isRecord(value) || typeof value.requestId !== "string") return null;
  return {
    requestId: value.requestId,
    ...nullableField("title", value.title),
    ...nullableField("detail", value.detail),
  };
}

function parsePendingElicitation(value: unknown) {
  if (!isRecord(value)) return null;
  if (typeof value.requestId !== "string" || typeof value.message !== "string") return null;
  return { requestId: value.requestId, message: value.message, schema: value.schema };
}

export function parseServerFrame(raw: string): ParsedServerFrame | null {
  try {
    const payload = JSON.parse(raw) as unknown;
    if (!isRecord(payload)) return null;

    if (payload.type === "snapshot") {
      if (payload.protocolVersion !== SESSION_PROTOCOL_VERSION) return null;
      if (!isCursor(payload.cursor) || typeof payload.model !== "string") return null;
      if (typeof payload.reset !== "boolean") return null;
      if (payload.turnState !== "idle" && payload.turnState !== "busy") return null;
      const pending = parseOptional(payload.pendingPermission, parsePendingPermission);
      if (pending === null) return null;
      const pendingElicitation = parseOptional(payload.pendingElicitation, parsePendingElicitation);
      if (pendingElicitation === null) return null;
      const sessionConfigOptions = parseLiveConfigOptions(payload.sessionConfigOptions);
      const availableCommands = parseLiveAvailableCommands(payload.availableCommands);
      const promptCapabilities = parseLivePromptCapabilities(payload.promptCapabilities);
      const transcriptError = parseTranscriptError(payload.transcriptError);
      if (transcriptError === null) return null;
      const transcript = parseSnapshotTranscript(payload, payload.cursor);
      if (transcript === null || (transcript !== undefined && !payload.reset)) return null;
      const transcriptFrom = parseCursorField(payload.transcriptFrom);
      const transcriptFloor = parseCursorField(payload.transcriptFloor);
      if (transcriptFrom === null || transcriptFloor === null) return null;
      if (transcript === undefined) {
        if (transcriptFrom !== undefined || transcriptFloor !== undefined) return null;
      } else {
        const firstCursor = transcript.length > 0 ? transcript[0].cursor : payload.cursor;
        if (transcriptFrom !== undefined && transcriptFrom > Math.min(firstCursor, payload.cursor)) {
          return null;
        }
        if (transcriptFloor !== undefined && transcriptFrom !== undefined) {
          if (transcriptFloor > transcriptFrom) return null;
        }
      }
      return {
        kind: "snapshot",
        snapshot: {
          type: "snapshot",
          protocolVersion: SESSION_PROTOCOL_VERSION,
          cursor: payload.cursor,
          model: payload.model,
          turnState: payload.turnState,
          reset: payload.reset,
          ...(payload.agentPending === true ? { agentPending: true } : {}),
          ...(sessionConfigOptions ? { sessionConfigOptions } : {}),
          ...(availableCommands !== undefined ? { availableCommands } : {}),
          ...(promptCapabilities !== undefined ? { promptCapabilities } : {}),
          ...(pending ? { pendingPermission: pending } : {}),
          ...(pendingElicitation ? { pendingElicitation } : {}),
          ...(transcriptError !== undefined ? { transcriptError } : {}),
          ...(payload.promptsBlocked === true ? { promptsBlocked: true } : {}),
          ...(transcript !== undefined ? { transcript } : {}),
          ...(transcriptFrom !== undefined ? { transcriptFrom } : {}),
          ...(transcriptFloor !== undefined ? { transcriptFloor } : {}),
        },
      };
    }

    if (payload.type === "event") {
      const parsed = parseEventFrame(payload);
      return parsed ? { kind: "event", ...parsed } : null;
    }

    const legacy = parsePayload(payload);
    return legacy ? { kind: "event", cursor: 0, event: legacy } : null;
  } catch {
    return null;
  }
}
