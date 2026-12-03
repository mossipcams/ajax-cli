import type { WebSessionSocket, WebSessionTransportPlatform } from "./contracts";

const OPEN_READY_STATE = 1;
const BROWSER_CHAT_HANDLE_PREFIX = "@browser:";

export function browserChatHandle(agent: string): string {
  return `${BROWSER_CHAT_HANDLE_PREFIX}${agent}`;
}

export function browserChatModelKey(agent: string): string {
  return `ajax.browserChat.model.${agent}`;
}

function readBrowserChatModel(agent: string): string | undefined {
  try {
    const value = localStorage.getItem(browserChatModelKey(agent));
    return value?.trim() || undefined;
  } catch {
    return undefined;
  }
}

export function sessionSocketUrl(
  handle: string,
  model?: string,
  cursor?: number,
  tailSnapshot?: boolean,
): string {
  const protocol =
    typeof location !== "undefined" && location.protocol === "https:" ? "wss:" : "ws:";
  const host = typeof location !== "undefined" ? location.host : "localhost";
  let base: string;
  let effectiveModel = model;
  if (handle.startsWith(BROWSER_CHAT_HANDLE_PREFIX)) {
    const agent = handle.slice(BROWSER_CHAT_HANDLE_PREFIX.length);
    effectiveModel = model ?? readBrowserChatModel(agent);
    base = `${protocol}//${host}/api/browser/chat/${encodeURIComponent(agent)}`;
  } else {
    base = `${protocol}//${host}/api/tasks/${encodeURIComponent(handle)}/session`;
  }
  const params = new URLSearchParams();
  if (effectiveModel) params.set("model", effectiveModel);
  if (cursor !== undefined) params.set("cursor", String(cursor));
  if (tailSnapshot === true) params.set("snapshotTail", "1");
  const qs = params.toString();
  return qs ? `${base}?${qs}` : base;
}

export function newPromptId(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) return crypto.randomUUID();
  return `${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

function wrapNativeSocket(socket: WebSocket): WebSessionSocket {
  return {
    get readyState() {
      return socket.readyState;
    },
    send(data) {
      socket.send(data);
    },
    close() {
      socket.close();
    },
    addEventListener(type, listener) {
      socket.addEventListener?.(type, listener as EventListener);
    },
    removeEventListener(type, listener) {
      socket.removeEventListener?.(type, listener as EventListener);
    },
  };
}

export function createBrowserWebSessionPlatform(): WebSessionTransportPlatform {
  return {
    openSocket(url) {
      return wrapNativeSocket(new WebSocket(url));
    },
  };
}

export function waitForSocketOpen(target: WebSessionSocket): Promise<void> {
  if (target.readyState === OPEN_READY_STATE) {
    return Promise.resolve();
  }
  return new Promise((resolve, reject) => {
    const onOpen = () => {
      cleanup();
      resolve();
    };
    const onError = () => {
      cleanup();
      reject(new Error("Session WebSocket failed to open"));
    };
    const onClose = () => {
      cleanup();
      reject(new Error("Session WebSocket closed before open"));
    };
    const cleanup = () => {
      target.removeEventListener("open", onOpen);
      target.removeEventListener("error", onError);
      target.removeEventListener("close", onClose);
    };
    target.addEventListener("open", onOpen);
    target.addEventListener("error", onError);
    target.addEventListener("close", onClose);
  });
}

export { OPEN_READY_STATE };
