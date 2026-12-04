import {
  attemptSessionExpiryNavigation,
  isRenewalNetworkFailure,
  renewBrowserSession,
} from "@/shared/lib/api";

export type BrowserConnectionStatus =
  | "connecting"
  | "connected"
  | "reconnecting"
  | "unavailable";

export interface BrowserTabInfo {
  id: string;
  url: string;
  title: string;
  active: boolean;
}

export interface BrowserActionRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface BrowserFieldRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type BrowserLockHolder = { kind: "agent" } | { kind: "user"; handle: string };

export const GLOBAL_BROWSER_HANDLE = "@global";

export interface BrowserAllTabInfo extends BrowserTabInfo {
  owner: string;
}

interface BrowserConnectionEvents {
  onFrame(buf: ArrayBuffer): void;
  onTabs(tabs: BrowserTabInfo[]): void;
  onViewport(width: number, height: number): void;
  onAction(kind: string, rect: BrowserActionRect | null): void;
  onStatus(status: BrowserConnectionStatus): void;
  onOpen(isReconnect: boolean): void;
  onLock(holder: BrowserLockHolder): void;
  onMode?: (mode: string, viewport: string) => void;
  onAllTabs?: (tabs: BrowserAllTabInfo[]) => void;
  onFields?: (rects: BrowserFieldRect[]) => void;
  onError?: (message: string) => void;
}

function navigateHostPart(raw: string): string {
  const withoutPath = raw.split(/[/?#]/)[0];
  if (withoutPath.startsWith("[")) {
    const close = withoutPath.indexOf("]");
    if (close >= 0) return withoutPath.slice(0, close + 1);
  }
  const colon = withoutPath.lastIndexOf(":");
  if (colon > 0 && /^\d+$/.test(withoutPath.slice(colon + 1))) {
    return withoutPath.slice(0, colon);
  }
  return withoutPath;
}

export function normalizeNavigateUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return trimmed;
  if (/^[a-zA-Z][a-zA-Z\d+\-.]*:\/\//.test(trimmed)) return trimmed;
  if (/^(mailto|tel|data|javascript|ftp|file):/i.test(trimmed)) return trimmed;
  const hostPart = navigateHostPart(trimmed);
  const useHttp =
    hostPart === "localhost" ||
    hostPart === "[::1]" ||
    /^\d{1,3}(\.\d{1,3}){3}$/.test(hostPart) ||
    hostPart.endsWith(".local") ||
    hostPart.endsWith(".test") ||
    hostPart.endsWith(".internal");
  return `${useHttp ? "http" : "https"}://${trimmed}`;
}

export interface BrowserConnection {
  ack(): void;
  resize(width: number, height: number, dpr: number): void;
  history(action: "back" | "forward" | "reload"): void;
  reconnectNow(): void;
  dispose(): void;
  take(): void;
  release(): void;
  tap(x: number, y: number): void;
  scroll(x: number, y: number, dx: number, dy: number): void;
  touch(phase: "start" | "move" | "end" | "cancel", x: number, y: number): void;
  text(text: string): void;
  key(key: string): void;
  switchTab(id: string): void;
  navigate(url: string): void;
}

const RECONNECT_MAX_DELAY_MS = 15000;
const IMMEDIATE_FAILURE_LIMIT = 5;
const STABLE_OPEN_MS = 1000;

function taskBrowserWebSocketUrl(handle: string): string {
  const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
  if (handle === GLOBAL_BROWSER_HANDLE) {
    return `${protocol}//${window.location.host}/api/browser`;
  }
  return `${protocol}//${window.location.host}/api/tasks/${encodeURIComponent(handle)}/browser`;
}

export function connectTaskBrowser(
  handle: string,
  events: BrowserConnectionEvents,
): BrowserConnection {
  let socket: WebSocket | undefined;
  let reconnectAttempts = 0;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let everOpened = false;
  let dialOpened = false;
  let dialOpenedAt: number | undefined;
  let unstableOpenFailures = 0;
  let sessionRenewTried = false;
  let disposed = false;
  let supersedingDial = false;
  let status: BrowserConnectionStatus = "connecting";
  let paneWidth = 0;
  let paneHeight = 0;
  let paneDpr = 1;

  const setStatus = (next: BrowserConnectionStatus) => {
    status = next;
    events.onStatus(next);
  };

  const sendHello = () => {
    if (!socket || socket.readyState !== WebSocket.OPEN) return;
    if (paneWidth <= 0 || paneHeight <= 0) return;
    socket.send(
      JSON.stringify({ type: "hello", width: paneWidth, height: paneHeight, dpr: paneDpr }),
    );
  };

  const sendJson = (payload: object) => {
    if (!socket || socket.readyState !== WebSocket.OPEN) return;
    socket.send(JSON.stringify(payload));
  };

  const handleJsonMessage = (text: string) => {
    let payload: {
      type?: string;
      tabs?: BrowserTabInfo[];
      width?: number;
      height?: number;
      kind?: string;
      rect?: BrowserActionRect | null;
      rects?: unknown[];
      holder?: string;
      handle?: string;
      mode?: string;
      viewport?: string;
      owner?: string;
      message?: string;
    };
    try {
      payload = JSON.parse(text) as typeof payload;
    } catch {
      return;
    }
    if (payload.type === "tabs" && Array.isArray(payload.tabs)) {
      events.onTabs(payload.tabs);
      return;
    }
    if (payload.type === "viewport") {
      if (typeof payload.width === "number" && typeof payload.height === "number") {
        events.onViewport(payload.width, payload.height);
      }
      return;
    }
    if (payload.type === "action") {
      const rect =
        payload.rect &&
        typeof payload.rect === "object" &&
        typeof payload.rect.x === "number"
          ? payload.rect
          : null;
      events.onAction(payload.kind ?? "", rect);
      return;
    }
    if (payload.type === "mode") {
      if (typeof payload.mode === "string" && typeof payload.viewport === "string") {
        events.onMode?.(payload.mode, payload.viewport);
      }
      return;
    }
    if (payload.type === "all_tabs" && Array.isArray(payload.tabs)) {
      events.onAllTabs?.(payload.tabs as BrowserAllTabInfo[]);
      return;
    }
    if (payload.type === "fields" && Array.isArray(payload.rects)) {
      events.onFields?.(
        payload.rects.filter((entry): entry is BrowserFieldRect => {
          return (
            typeof entry === "object" &&
            entry !== null &&
            Number.isFinite((entry as BrowserFieldRect).x) &&
            Number.isFinite((entry as BrowserFieldRect).y) &&
            Number.isFinite((entry as BrowserFieldRect).width) &&
            Number.isFinite((entry as BrowserFieldRect).height)
          );
        }),
      );
      return;
    }
    if (payload.type === "lock") {
      if (payload.holder === "agent") {
        events.onLock({ kind: "agent" });
      } else if (payload.holder === "user" && typeof payload.handle === "string") {
        events.onLock({ kind: "user", handle: payload.handle });
      }
      return;
    }
    if (payload.type === "error" && typeof payload.message === "string") {
      events.onError?.(payload.message);
    }
  };

  const onSocketMessage = (event: MessageEvent) => {
    const raw = event.data;
    if (typeof raw === "string") {
      handleJsonMessage(raw);
      return;
    }
    if (raw instanceof ArrayBuffer) {
      events.onFrame(raw);
    }
  };

  const scheduleReconnect = (stableOpen = false) => {
    if (disposed) return;
    setStatus("reconnecting");
    const immediateAfterOpen =
      stableOpen && document.visibilityState === "visible" && reconnectAttempts === 0;
    const delay = immediateAfterOpen
      ? 0
      : Math.min(RECONNECT_MAX_DELAY_MS, 1000 * 2 ** reconnectAttempts);
    reconnectAttempts += 1;
    if (reconnectTimer) clearTimeout(reconnectTimer);
    reconnectTimer = setTimeout(() => {
      if (disposed) return;
      if (document.visibilityState !== "visible") return;
      connect();
    }, delay);
  };

  const redialNow = () => {
    if (disposed) return;
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = undefined;
    }
    reconnectAttempts = 0;
    setStatus("connecting");
    connect();
  };

  const reconnectNow = () => {
    unstableOpenFailures = 0;
    redialNow();
  };

  function connect() {
    dialOpened = false;
    dialOpenedAt = undefined;
    const priorSocket = socket;
    const dialSocket = new WebSocket(taskBrowserWebSocketUrl(handle));
    socket = dialSocket;
    dialSocket.binaryType = "arraybuffer";
    if (priorSocket) {
      supersedingDial = true;
      priorSocket.close();
      supersedingDial = false;
    }
    dialSocket.addEventListener("open", () => {
      if (socket !== dialSocket) return;
      const isReconnect = everOpened;
      everOpened = true;
      dialOpened = true;
      dialOpenedAt = Date.now();
      sessionRenewTried = false;
      setStatus("connected");
      sendHello();
      events.onOpen(isReconnect);
    });
    dialSocket.addEventListener("message", onSocketMessage);
    dialSocket.addEventListener("error", () => {});
    dialSocket.addEventListener("close", () => {
      if (socket !== dialSocket) return;
      if (supersedingDial) return;
      if (disposed) return;
      const stableOpen =
        dialOpenedAt !== undefined && Date.now() - dialOpenedAt >= STABLE_OPEN_MS;
      if (dialOpened) {
        if (stableOpen) {
          unstableOpenFailures = 0;
          reconnectAttempts = 0;
        } else {
          unstableOpenFailures += 1;
          if (unstableOpenFailures >= IMMEDIATE_FAILURE_LIMIT) {
            setStatus("unavailable");
            return;
          }
        }
      }
      if (!dialOpened && !sessionRenewTried) {
        sessionRenewTried = true;
        setStatus("reconnecting");
        void renewBrowserSession().then(
          () => {
            if (!disposed) redialNow();
          },
          (error: unknown) => {
            if (!isRenewalNetworkFailure(error)) attemptSessionExpiryNavigation();
            if (!disposed) scheduleReconnect();
          },
        );
        return;
      }
      if (!everOpened && reconnectAttempts >= IMMEDIATE_FAILURE_LIMIT) {
        setStatus("unavailable");
        return;
      }
      scheduleReconnect(stableOpen);
    });
  }

  const onVisibility = () => {
    if (document.visibilityState === "visible" && status === "reconnecting") {
      redialNow();
    }
  };
  document.addEventListener("visibilitychange", onVisibility);

  connect();

  return {
    ack() {
      sendJson({ type: "ack" });
    },
    resize(width: number, height: number, dpr: number) {
      paneWidth = width;
      paneHeight = height;
      paneDpr = dpr;
      sendHello();
    },
    history(action: "back" | "forward" | "reload") {
      sendJson({ type: "history", action });
    },
    reconnectNow,
    dispose() {
      disposed = true;
      if (reconnectTimer) clearTimeout(reconnectTimer);
      document.removeEventListener("visibilitychange", onVisibility);
      socket?.close();
      socket = undefined;
    },
    take() {
      sendJson({ type: "take" });
    },
    release() {
      sendJson({ type: "release" });
    },
    tap(x: number, y: number) {
      sendJson({ type: "tap", x, y });
    },
    scroll(x: number, y: number, dx: number, dy: number) {
      sendJson({ type: "scroll", x, y, dx, dy });
    },
    touch(phase: "start" | "move" | "end" | "cancel", x: number, y: number) {
      sendJson({ type: "touch", phase, x, y });
    },
    text(text: string) {
      sendJson({ type: "text", text });
    },
    key(key: string) {
      sendJson({ type: "key", key });
    },
    switchTab(id: string) {
      sendJson({ type: "tab", id });
    },
    navigate(url: string) {
      sendJson({ type: "navigate", url });
    },
  };
}