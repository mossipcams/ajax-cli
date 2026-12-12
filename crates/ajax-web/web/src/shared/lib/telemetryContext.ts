import { parseRoute } from "@/shared/lib/routes";

const INSTALL_ID_KEY = "ajax:telemetry:install_id";
const SESSION_ID_KEY = "ajax:telemetry:session_id";
const SEQUENCE_KEY = "ajax:telemetry:sequence";
const IOS_VERSION_RE = /(?:iPhone OS|CPU OS)\s+(\d+[._]\d+(?:[._]\d+)?)/;

function safeStorageGet(storage: Storage, key: string): string | null {
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

function safeStorageSet(storage: Storage, key: string, value: string): void {
  try {
    storage.setItem(key, value);
  } catch {
  }
}

function readOrCreateId(storage: Storage, key: string): string {
  const existing = safeStorageGet(storage, key);
  if (existing) {
    return existing;
  }
  const id = generateId();
  safeStorageSet(storage, key, id);
  return id;
}

export function generateId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
    const bytes = new Uint8Array(16);
    crypto.getRandomValues(bytes);
    return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  }
  return `ajax-${Date.now().toString(36)}`;
}

export function isStandaloneDisplay(): boolean {
  if (typeof window === "undefined") {
    return false;
  }
  const nav = navigator as Navigator & { standalone?: boolean };
  if (nav.standalone === true) {
    return true;
  }
  try {
    return window.matchMedia("(display-mode: standalone)").matches;
  } catch {
    return false;
  }
}

export function getInstallId(): string {
  return readOrCreateId(localStorage, INSTALL_ID_KEY);
}

export function getSessionId(): string {
  return readOrCreateId(sessionStorage, SESSION_ID_KEY);
}

export function nextSequence(): number {
  const installId = getInstallId();
  const raw = safeStorageGet(localStorage, SEQUENCE_KEY);
  let parsed: { install_id: string; seq: number } | null = null;
  if (raw) {
    try {
      parsed = JSON.parse(raw) as { install_id: string; seq: number };
    } catch {
      parsed = null;
    }
  }
  const next =
    parsed?.install_id === installId && Number.isFinite(parsed.seq) ? parsed.seq + 1 : 1;
  safeStorageSet(
    localStorage,
    SEQUENCE_KEY,
    JSON.stringify({ install_id: installId, seq: next }),
  );
  return next;
}

function readViewport(): { viewport_w: number; viewport_h: number } {
  return typeof window === "undefined"
    ? { viewport_w: 0, viewport_h: 0 }
    : { viewport_w: window.innerWidth, viewport_h: window.innerHeight };
}

function readIosVersion(): string | undefined {
  if (typeof navigator === "undefined") {
    return undefined;
  }
  return navigator.userAgent.match(IOS_VERSION_RE)?.[1].replace(/_/g, ".");
}

function readRoute(): string {
  return typeof window === "undefined" ? "" : window.location.hash || "#/";
}

export function readAppVersion(): string | undefined {
  const version = document
    .querySelector('meta[name="ajax-app-version"]')
    ?.getAttribute("content")
    ?.trim();
  if (!version || version === "__AJAX_APP_VERSION__") {
    return undefined;
  }
  return version;
}

export function readHost(): string {
  return typeof window === "undefined" ? "" : window.location.hostname;
}

function readOnline(): boolean {
  return typeof navigator === "undefined" ? true : navigator.onLine;
}

function readVisibility(): DocumentVisibilityState {
  return typeof document === "undefined" ? "visible" : document.visibilityState;
}

function readConnectionType(): string | undefined {
  if (typeof navigator === "undefined") {
    return undefined;
  }
  const connection = (navigator as { connection?: { effectiveType?: string } }).connection;
  return connection?.effectiveType?.trim() || undefined;
}

function readPixelRatio(): number {
  return typeof window === "undefined" ? 0 : Math.round(window.devicePixelRatio * 100) / 100;
}

interface EventContext {
  event_id: string;
  session_id: string;
  install_id: string;
  sequence: number;
  app_version?: string;
  route: string;
  route_kind: string;
  host: string;
  online: boolean;
  visibility: DocumentVisibilityState;
  connection_type?: string;
  pixel_ratio: number;
  ios_version?: string;
  viewport_w: number;
  viewport_h: number;
  standalone: boolean;
}

export function buildEventContext(): EventContext {
  const { viewport_w, viewport_h } = readViewport();
  const app_version = readAppVersion();
  const ios_version = readIosVersion();
  const connection_type = readConnectionType();
  return {
    event_id: generateId(),
    session_id: getSessionId(),
    install_id: getInstallId(),
    sequence: nextSequence(),
    ...(app_version ? { app_version } : {}),
    route: readRoute(),
    route_kind: parseRoute(readRoute()).kind,
    host: readHost(),
    online: readOnline(),
    visibility: readVisibility(),
    ...(connection_type ? { connection_type } : {}),
    pixel_ratio: readPixelRatio(),
    ...(ios_version ? { ios_version } : {}),
    viewport_w,
    viewport_h,
    standalone: isStandaloneDisplay(),
  };
}

export function resetTelemetryContextForTests(): void {
  try {
    localStorage.removeItem(INSTALL_ID_KEY);
    localStorage.removeItem(SEQUENCE_KEY);
    sessionStorage.removeItem(SESSION_ID_KEY);
  } catch {
  }
}
