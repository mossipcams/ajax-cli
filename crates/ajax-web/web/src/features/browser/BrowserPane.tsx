import { useEffect, useRef, useState } from "react";
import {
  connectTaskBrowser,
  type BrowserActionRect,
  type BrowserConnection,
  type BrowserConnectionStatus,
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

interface Props {
  handle: string;
  onTabsChange?: (tabs: BrowserTabInfo[]) => void;
  onStatusChange?: (status: BrowserConnectionStatus) => void;
}

export default function BrowserPane({ handle, onTabsChange, onStatusChange }: Props) {
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const connectionRef = useRef<BrowserConnection | null>(null);
  const decodePendingRef = useRef(false);
  const queuedFrameRef = useRef<ArrayBuffer | null>(null);
  const drawMetricsRef = useRef<DrawMetrics | null>(null);
  const rippleKeyRef = useRef(0);
  const onTabsChangeRef = useRef(onTabsChange);
  const onStatusChangeRef = useRef(onStatusChange);
  onTabsChangeRef.current = onTabsChange;
  onStatusChangeRef.current = onStatusChange;

  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [ripples, setRipples] = useState<RippleState[]>([]);

  const statusVisible = status !== "connected";
  const showReconnect = status === "reconnecting" || status === "unavailable";
  const emptyTabs = tabs.length === 0 && status === "connected";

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
      onOpen: () => {
        measureAndResize();
      },
    });
    connectionRef.current = connection;

    const observer = new ResizeObserver(() => measureAndResize());
    if (wrapRef.current) observer.observe(wrapRef.current);

    measureAndResize();
    clearCanvas();

    return () => {
      observer.disconnect();
      connection.dispose();
      connectionRef.current = null;
    };
  }, [handle]);

  return (
    <section
      className="browser-panel"
      data-testid="task-browser-panel"
      aria-label="Task browser"
    >
      <div className="browser-view-wrap" ref={wrapRef} data-testid="browser-view-wrap">
        <canvas ref={canvasRef} className="browser-canvas" data-testid="browser-canvas" />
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
            <p className="browser-empty-title">No browser tab yet</p>
            <p className="browser-empty-hint">The agent opens one when it browses.</p>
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

export type { BrowserTabInfo, BrowserConnectionStatus };