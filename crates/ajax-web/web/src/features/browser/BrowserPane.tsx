import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import {
  connectTaskBrowser,
  type BrowserActionRect,
  type BrowserAllTabInfo,
  type BrowserConnection,
  type BrowserConnectionStatus,
  type BrowserLockHolder,
  type BrowserFieldRect,
  type BrowserTabInfo,
} from "./browserConnection";

interface RippleState {
  key: number;
  left: number;
  top: number;
  width: number;
  height: number;
}

interface DrawMetrics {
  drawnWidth: number;
  drawnHeight: number;
  offsetX: number;
  offsetY: number;
  viewportWidth: number;
  viewportHeight: number;
}

const STATUS_LABELS: Record<BrowserConnectionStatus, string> = {
  connecting: "Connecting…",
  connected: "Connected",
  reconnecting: "Reconnecting…",
  unavailable: "Unavailable",
};

const TAP_THRESHOLD_PX = 10;
const DRIVING_KEYS = new Set([
  "Enter",
  "Backspace",
  "Tab",
  "Escape",
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
]);

interface Props {
  handle: string;
  onTabsChange?: (tabs: BrowserTabInfo[]) => void;
  onStatusChange?: (status: BrowserConnectionStatus) => void;
  onLockChange?: (holder: BrowserLockHolder) => void;
  onModeChange?: (mode: string, viewport: string) => void;
  onAllTabsChange?: (tabs: BrowserAllTabInfo[]) => void;
  onError?: (message: string) => void;
  onFieldsChange?: (rects: BrowserFieldRect[]) => void;
  controlRef?: RefObject<BrowserConnection | null>;
  keyboardInputRef?: RefObject<HTMLInputElement | null>;
  driving?: boolean;
  emptyTitle?: string;
  emptyHint?: string;
}

export default function BrowserPane({
  handle,
  onTabsChange,
  onStatusChange,
  onLockChange,
  onModeChange,
  onAllTabsChange,
  onError,
  onFieldsChange,
  controlRef,
  keyboardInputRef,
  driving = false,
  emptyTitle = "No browser tab yet",
  emptyHint = "The agent opens one when it browses.",
}: Props) {
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const connectionRef = useRef<BrowserConnection | null>(null);
  const decodePendingRef = useRef(false);
  const queuedFrameRef = useRef<ArrayBuffer | null>(null);
  const drawMetricsRef = useRef<DrawMetrics | null>(null);
  const rippleKeyRef = useRef(0);
  const onTabsChangeRef = useRef(onTabsChange);
  const onStatusChangeRef = useRef(onStatusChange);
  const onLockChangeRef = useRef(onLockChange);
  const onModeChangeRef = useRef(onModeChange);
  const onAllTabsChangeRef = useRef(onAllTabsChange);
  const onErrorRef = useRef(onError);
  const onFieldsChangeRef = useRef(onFieldsChange);
  const drivingRef = useRef(driving);
  onTabsChangeRef.current = onTabsChange;
  onStatusChangeRef.current = onStatusChange;
  onLockChangeRef.current = onLockChange;
  onModeChangeRef.current = onModeChange;
  onAllTabsChangeRef.current = onAllTabsChange;
  onErrorRef.current = onError;
  onFieldsChangeRef.current = onFieldsChange;
  drivingRef.current = driving;

  const pointerRef = useRef<{
    startClientX: number;
    startClientY: number;
    lastClientX: number;
    lastClientY: number;
    pageX: number;
    pageY: number;
    dragging: boolean;
    pointerId: number;
  } | null>(null);
  const scrollAccumRef = useRef({ dx: 0, dy: 0 });
  const scrollFrameRef = useRef<number | null>(null);
  const touchMoveRef = useRef<{ x: number; y: number } | null>(null);
  const touchFrameRef = useRef<number | null>(null);
  const viewportRef = useRef("desktop");
  const fieldRectsRef = useRef<BrowserFieldRect[]>([]);

  useEffect(() => {
    if (!driving) fieldRectsRef.current = [];
  }, [driving]);

  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [ripples, setRipples] = useState<RippleState[]>([]);

  const statusVisible = status !== "connected";
  const showReconnect = status === "reconnecting" || status === "unavailable";
  const emptyTabs = tabs.length === 0 && status === "connected";

  const pageCoordsFromClient = useCallback((clientX: number, clientY: number) => {
    const wrap = wrapRef.current;
    const metrics = drawMetricsRef.current;
    if (!wrap || !metrics || metrics.viewportWidth <= 0 || metrics.drawnWidth <= 0) return null;
    const rect = wrap.getBoundingClientRect();
    const cssX = clientX - rect.left;
    const cssY = clientY - rect.top;
    if (
      cssX < metrics.offsetX ||
      cssY < metrics.offsetY ||
      cssX > metrics.offsetX + metrics.drawnWidth ||
      cssY > metrics.offsetY + metrics.drawnHeight
    ) {
      return null;
    }
    const scale = metrics.drawnWidth / metrics.viewportWidth;
    return {
      x: (cssX - metrics.offsetX) / scale,
      y: (cssY - metrics.offsetY) / scale,
    };
  }, []);

  const flushScroll = useCallback(() => {
    scrollFrameRef.current = null;
    const pointer = pointerRef.current;
    const { dx, dy } = scrollAccumRef.current;
    if (!pointer || (dx === 0 && dy === 0)) return;
    connectionRef.current?.scroll(pointer.pageX, pointer.pageY, dx, dy);
    scrollAccumRef.current = { dx: 0, dy: 0 };
  }, []);

  const flushTouchMove = useCallback(() => {
    touchFrameRef.current = null;
    const point = touchMoveRef.current;
    if (!point) return;
    touchMoveRef.current = null;
    connectionRef.current?.touch("move", point.x, point.y);
  }, []);

  const queueScrollDelta = useCallback(
    (fingerDx: number, fingerDy: number) => {
      const metrics = drawMetricsRef.current;
      if (!metrics || metrics.viewportWidth <= 0 || metrics.drawnWidth <= 0) return;
      const scale = metrics.drawnWidth / metrics.viewportWidth;
      scrollAccumRef.current.dx += fingerDx / scale;
      scrollAccumRef.current.dy += fingerDy / scale;
      if (scrollFrameRef.current === null) {
        scrollFrameRef.current = requestAnimationFrame(flushScroll);
      }
    },
    [flushScroll],
  );

  const onCanvasPointerDown = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!drivingRef.current) return;
    const page = pageCoordsFromClient(event.clientX, event.clientY);
    if (!page) return;
    if (typeof event.currentTarget.setPointerCapture === "function") {
      event.currentTarget.setPointerCapture(event.pointerId);
    }
    pointerRef.current = {
      startClientX: event.clientX,
      startClientY: event.clientY,
      lastClientX: event.clientX,
      lastClientY: event.clientY,
      pageX: page.x,
      pageY: page.y,
      dragging: false,
      pointerId: event.pointerId,
    };
    if (viewportRef.current === "mobile") {
      connectionRef.current?.touch("start", page.x, page.y);
    }
  };

  const onCanvasPointerMove = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!drivingRef.current) return;
    const pointer = pointerRef.current;
    if (!pointer || pointer.pointerId !== event.pointerId) return;
    const distX = event.clientX - pointer.startClientX;
    const distY = event.clientY - pointer.startClientY;
    if (!pointer.dragging && Math.hypot(distX, distY) >= TAP_THRESHOLD_PX) {
      pointer.dragging = true;
    }
    if (pointer.dragging) {
      const fingerDx = pointer.lastClientX - event.clientX;
      const fingerDy = pointer.lastClientY - event.clientY;
      if (viewportRef.current === "mobile") {
        const page = pageCoordsFromClient(event.clientX, event.clientY);
        if (page) {
          pointer.pageX = page.x;
          pointer.pageY = page.y;
          touchMoveRef.current = { x: page.x, y: page.y };
          if (touchFrameRef.current === null) {
            touchFrameRef.current = requestAnimationFrame(flushTouchMove);
          }
        }
      } else {
        queueScrollDelta(fingerDx, fingerDy);
      }
      pointer.lastClientX = event.clientX;
      pointer.lastClientY = event.clientY;
    }
  };

  const onCanvasPointerUp = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!drivingRef.current) return;
    const pointer = pointerRef.current;
    if (!pointer || pointer.pointerId !== event.pointerId) return;
    if (viewportRef.current === "mobile") {
      if (touchFrameRef.current !== null) {
        cancelAnimationFrame(touchFrameRef.current);
        touchFrameRef.current = null;
      }
      flushTouchMove();
    } else if (scrollFrameRef.current !== null) {
      cancelAnimationFrame(scrollFrameRef.current);
      scrollFrameRef.current = null;
      flushScroll();
    }
    if (!pointer.dragging) {
      const input = keyboardInputRef?.current;
      const inField = fieldRectsRef.current.some(
        (r) =>
          pointer.pageX >= r.x - 4 &&
          pointer.pageX <= r.x + r.width + 4 &&
          pointer.pageY >= r.y - 4 &&
          pointer.pageY <= r.y + r.height + 4,
      );
      if (input) {
        if (inField) input.focus({ preventScroll: true });
        else if (document.activeElement === input) input.blur();
      }
    }
    if (viewportRef.current === "mobile") {
      connectionRef.current?.touch("end", pointer.pageX, pointer.pageY);
    } else if (!pointer.dragging) {
      connectionRef.current?.tap(pointer.pageX, pointer.pageY);
    }
    pointerRef.current = null;
  };

  const onCanvasMouseDown = (event: ReactMouseEvent<HTMLCanvasElement>) => {
    if (drivingRef.current) event.preventDefault();
  };

  const onCanvasPointerCancel = () => {
    if (touchFrameRef.current !== null) {
      cancelAnimationFrame(touchFrameRef.current);
      touchFrameRef.current = null;
      touchMoveRef.current = null;
    }
    const pointer = pointerRef.current;
    if (viewportRef.current === "mobile" && pointer) {
      connectionRef.current?.touch("cancel", pointer.pageX, pointer.pageY);
    }
    if (scrollFrameRef.current !== null) {
      cancelAnimationFrame(scrollFrameRef.current);
      scrollFrameRef.current = null;
      flushScroll();
    }
    pointerRef.current = null;
  };

  const onKeyboardInput = (event: React.FormEvent<HTMLInputElement>) => {
    if (!drivingRef.current) return;
    const el = event.currentTarget;
    const value = el.value;
    if (value) {
      connectionRef.current?.text(value);
      el.value = "";
    }
  };

  const onKeyboardKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (!drivingRef.current) return;
    if (DRIVING_KEYS.has(event.key)) {
      event.preventDefault();
      connectionRef.current?.key(event.key);
    }
  };

  const measureAndResize = () => {
    const wrap = wrapRef.current;
    const connection = connectionRef.current;
    if (!wrap || !connection) return;
    const rect = wrap.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const cssW = Math.max(1, Math.round(rect.width));
    const cssH = Math.max(1, Math.round(rect.height));
    const canvas = canvasRef.current;
    if (canvas) {
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      canvas.style.width = `${cssW}px`;
      canvas.style.height = `${cssH}px`;
    }
    connection.resize(cssW, cssH, dpr);
  };

  const clearCanvas = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--paper").trim() || "#1a1a1a";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  };

  const placeRipple = (rect: BrowserActionRect) => {
    const metrics = drawMetricsRef.current;
    if (!metrics || metrics.viewportWidth <= 0) return;
    const scale = metrics.drawnWidth / metrics.viewportWidth;
    const left = metrics.offsetX + rect.x * scale;
    const top = metrics.offsetY + rect.y * scale;
    const width = rect.width * scale;
    const height = rect.height * scale;
    rippleKeyRef.current += 1;
    const ripple: RippleState = { key: rippleKeyRef.current, left, top, width, height };
    setRipples((prev) => [...prev, ripple]);
    window.setTimeout(() => {
      setRipples((prev) => prev.filter((r) => r.key !== ripple.key));
    }, 600);
  };

  useEffect(() => {
    const drawFrame = async (buf: ArrayBuffer) => {
      const canvas = canvasRef.current;
      if (!canvas) {
        connectionRef.current?.ack();
        return;
      }
      const ctx = canvas.getContext("2d");
      if (!ctx) {
        connectionRef.current?.ack();
        return;
      }
      let bitmap: ImageBitmap | null = null;
      try {
        bitmap = await createImageBitmap(new Blob([buf], { type: "image/jpeg" }));
      } catch {
        connectionRef.current?.ack();
        return;
      }
      const dpr = window.devicePixelRatio || 1;
      const cw = canvas.width;
      const ch = canvas.height;
      const scale = Math.min(cw / bitmap.width, ch / bitmap.height);
      const drawnWidth = bitmap.width * scale;
      const drawnHeight = bitmap.height * scale;
      const offsetX = (cw - drawnWidth) / 2;
      const offsetY = (ch - drawnHeight) / 2;
      const metrics = drawMetricsRef.current;
      const viewportWidth = metrics?.viewportWidth ?? bitmap.width;
      const viewportHeight = metrics?.viewportHeight ?? bitmap.height;
      drawMetricsRef.current = {
        drawnWidth: drawnWidth / dpr,
        drawnHeight: drawnHeight / dpr,
        offsetX: offsetX / dpr,
        offsetY: offsetY / dpr,
        viewportWidth,
        viewportHeight,
      };
      clearCanvas();
      ctx.drawImage(bitmap, offsetX, offsetY, drawnWidth, drawnHeight);
      bitmap.close();
      connectionRef.current?.ack();
    };

    const processNextFrame = () => {
      if (decodePendingRef.current) return;
      const buf = queuedFrameRef.current;
      if (!buf) return;
      queuedFrameRef.current = null;
      decodePendingRef.current = true;
      void drawFrame(buf).finally(() => {
        decodePendingRef.current = false;
        processNextFrame();
      });
    };

    const enqueueFrame = (buf: ArrayBuffer) => {
      if (decodePendingRef.current) {
        queuedFrameRef.current = buf;
        return;
      }
      queuedFrameRef.current = buf;
      processNextFrame();
    };

    const connection = connectTaskBrowser(handle, {
      onFrame: enqueueFrame,
      onTabs: (next) => {
        setTabs(next);
        onTabsChangeRef.current?.(next);
      },
      onViewport: (width, height) => {
        const metrics = drawMetricsRef.current;
        if (metrics) {
          drawMetricsRef.current = { ...metrics, viewportWidth: width, viewportHeight: height };
        } else {
          drawMetricsRef.current = {
            drawnWidth: 0,
            drawnHeight: 0,
            offsetX: 0,
            offsetY: 0,
            viewportWidth: width,
            viewportHeight: height,
          };
        }
      },
      onAction: (_kind, rect) => {
        if (rect) placeRipple(rect);
      },
      onStatus: (next) => {
        setStatus(next);
        onStatusChangeRef.current?.(next);
      },
      onLock: (holder) => {
        onLockChangeRef.current?.(holder);
      },
      onMode: (mode, viewport) => {
        onModeChangeRef.current?.(mode, viewport);
        viewportRef.current = viewport;
      },
      onAllTabs: (allTabs) => {
        onAllTabsChangeRef.current?.(allTabs);
      },
      onError: (message) => {
        onErrorRef.current?.(message);
      },
      onFields: (rects) => {
        fieldRectsRef.current = rects;
        onFieldsChangeRef.current?.(rects);
      },
      onOpen: (isReconnect) => {
        if (isReconnect) fieldRectsRef.current = [];
        measureAndResize();
      },
    });
    connectionRef.current = connection;
    if (controlRef) controlRef.current = connection;

    const observer = new ResizeObserver(() => measureAndResize());
    if (wrapRef.current) observer.observe(wrapRef.current);

    measureAndResize();
    clearCanvas();

    return () => {
      observer.disconnect();
      connection.dispose();
      connectionRef.current = null;
      if (controlRef) controlRef.current = null;
    };
  }, [handle, controlRef]);

  return (
    <section
      className="browser-panel"
      data-testid="task-browser-panel"
      aria-label="Task browser"
    >
      <div className="browser-view-wrap" ref={wrapRef} data-testid="browser-view-wrap">
        <canvas
          ref={canvasRef}
          className="browser-canvas"
          data-testid="browser-canvas"
          style={driving ? { touchAction: "none" } : undefined}
          onPointerDown={driving ? onCanvasPointerDown : undefined}
          onPointerMove={driving ? onCanvasPointerMove : undefined}
          onPointerUp={driving ? onCanvasPointerUp : undefined}
          onPointerCancel={driving ? onCanvasPointerCancel : undefined}
          onMouseDown={driving ? onCanvasMouseDown : undefined}
        />
        <input
          ref={keyboardInputRef}
          type="text"
          inputMode="text"
          enterKeyHint="go"
          className="browser-keyboard-input"
          data-testid="browser-keyboard-input"
          aria-label="Type into the browser"
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          tabIndex={driving ? 0 : -1}
          onInput={onKeyboardInput}
          onKeyDown={onKeyboardKeyDown}
        />
        {ripples.map((ripple) => (
          <span
            key={ripple.key}
            className="browser-ripple"
            data-testid="browser-ripple"
            style={{
              left: ripple.left,
              top: ripple.top,
              width: ripple.width,
              height: ripple.height,
            }}
          />
        ))}
        {emptyTabs ? (
          <div className="browser-empty" data-testid="browser-empty">
            <p className="browser-empty-title">{emptyTitle}</p>
            <p className="browser-empty-hint">{emptyHint}</p>
          </div>
        ) : null}
      </div>
      <div
        className={`browser-status${statusVisible ? "" : " is-empty"}`}
        data-testid="browser-status"
        aria-hidden={statusVisible ? "false" : "true"}
      >
        {statusVisible ? (
          <>
            <span className="browser-status-label">{STATUS_LABELS[status]}</span>
            {showReconnect ? (
              <button
                type="button"
                className="browser-status-reconnect"
                data-testid="browser-status-reconnect"
                onClick={() => connectionRef.current?.reconnectNow()}
              >
                Reconnect
              </button>
            ) : null}
          </>
        ) : null}
      </div>
    </section>
  );
}

export type { BrowserTabInfo, BrowserConnectionStatus, BrowserLockHolder };