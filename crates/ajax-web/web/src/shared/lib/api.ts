import {
  assertCockpit,
  assertDetail,
  assertOperationResponse,
} from "./contracts";
import { RESTART_POLL_MS, RESTART_TIMEOUT_MS, UPDATE_CHECK_TIMEOUT_MS, GET_REQUEST_TIMEOUT_MS, DIFF_REQUEST_TIMEOUT_MS } from "./polling";
import {
  ApiError,
  type ApiErrorKind,
  type BrowserCockpitView,
  type BrowserTaskDetail,
  type DevDeployResponse,
  type OperationRequest,
  type OperationResponse,
  type PullRequestView,
  type PushTestSubscription,
  type PushVapidResponse,
  type StartTaskRequest,
  type TaskDiffView,
  type VersionResponse,
  type UpdateChannel,
  type UpdateOverview,
} from "./types";

export { ApiError };

interface CursorAuthStatus {
  present: boolean;
  valid: boolean | null;
  email: string | null;
  expiresAtMs: number | null;
  error: string | null;
}

export interface AgentAuthStatus {
  harness: "claude" | "codex" | "cursor" | "pi";
  installed: boolean;
  signedIn: boolean | null;
  detail: string | null;
}

interface AgentAuthReport {
  harnesses: AgentAuthStatus[];
}

export type CursorLoginPhase =
  | { phase: "idle" }
  | { phase: "waiting"; url: string }
  | { phase: "verifying" }
  | { phase: "succeeded"; email: string | null; expiresAtMs: number | null }
  | { phase: "failed"; message: string };

export function requestId(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
    return crypto.randomUUID();
  }
  return `${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

function classifyStatus(status: number): ApiErrorKind {
  if (status === 401) return "stale-session";
  if (status === 409) return "conflict";
  if (status === 422) return "terminal";
  if (status === 429) return "rate-limit";
  return "http";
}

function getOptions(timeoutMs: number = GET_REQUEST_TIMEOUT_MS, querySignal?: AbortSignal): RequestInit {
  const signal = querySignal
    ? AbortSignal.any([AbortSignal.timeout(timeoutMs), querySignal])
    : AbortSignal.timeout(timeoutMs);
  return {
    cache: "no-store",
    credentials: "same-origin",
    headers: { ...AJAX_PROTECTED_HEADERS },
    signal,
  };
}

const AJAX_FOREGROUND_HEADER = "X-Ajax-Foreground";

export const AJAX_PROTECTED_HEADERS = { "X-Requested-With": "XMLHttpRequest" };

function documentIsForeground(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "visible";
}

function cockpitGetOptions(timeoutMs: number = GET_REQUEST_TIMEOUT_MS): RequestInit {
  const options = getOptions(timeoutMs);
  if (!documentIsForeground()) return options;
  return {
    ...options,
    headers: {
      ...AJAX_PROTECTED_HEADERS,
      [AJAX_FOREGROUND_HEADER]: "1",
    },
  };
}

function sessionRenewOptions(): RequestInit {
  return {
    method: "POST",
    cache: "no-store",
    credentials: "same-origin",
    headers: { ...AJAX_PROTECTED_HEADERS },
    signal: AbortSignal.timeout(GET_REQUEST_TIMEOUT_MS),
  };
}

let browserSessionRenewal: Promise<void> | null = null;

const SESSION_RECOVERY_GUARD_KEY = "ajax.pwa.session-expiry-recovered";
let sessionExpiryNavigationStarted = false;

function clearSessionRecoveryGuard(): void {
  sessionExpiryNavigationStarted = false;
  try {
    if (sessionStorage.getItem(SESSION_RECOVERY_GUARD_KEY)) {
      sessionStorage.removeItem(SESSION_RECOVERY_GUARD_KEY);
    }
  } catch {
  }
}

export function attemptSessionExpiryNavigation(): boolean {
  if (sessionExpiryNavigationStarted) return false;
  try {
    if (sessionStorage.getItem(SESSION_RECOVERY_GUARD_KEY)) return false;
    sessionStorage.setItem(SESSION_RECOVERY_GUARD_KEY, "1");
  } catch {
  }
  sessionExpiryNavigationStarted = true;
  try {
    window.location.replace(window.location.href);
    return true;
  } catch {
    return false;
  }
}

async function readJson(response: Response): Promise<unknown> {
  const text = await response.text();
  if (!text) return {};
  try {
    return JSON.parse(text);
  } catch {
    return { error: text };
  }
}

export async function renewBrowserSession(): Promise<void> {
  if (!browserSessionRenewal) {
    browserSessionRenewal = (async () => {
      let response: Response;
      try {
        response = await fetch("/api/session", sessionRenewOptions());
      } catch (error) {
        throw rejectedProtectedFetch(error);
      }
      if (!response.ok) {
        throw new ApiError("stale-session", `HTTP ${response.status}`, response.status);
      }
      const payload = await readJson(response);
      const renewed =
        typeof payload === "object" && payload !== null && "ok" in payload && payload.ok === true;
      if (!renewed) {
        throw new ApiError(
          "stale-session",
          errorMessage(payload, "browser session renewal failed"),
          response.status,
        );
      }
    })().finally(() => {
      browserSessionRenewal = null;
    });
  }
  return browserSessionRenewal;
}

function rejectedProtectedFetch(error: unknown): ApiError {
  return new ApiError("network", error instanceof Error ? error.message : String(error));
}

export function isRenewalNetworkFailure(error: unknown): boolean {
  return error instanceof ApiError && error.kind === "network";
}

const RESUME_NETWORK_RETRY_MS = 300;

function shouldRetryRejectedFetch(error: unknown, init: RequestInit): boolean {
  if (init.signal?.aborted || !(error instanceof TypeError)) return false;
  return (init.method ?? "GET").toUpperCase() === "GET";
}

function rejectAuthProxyRedirect(response: Response): void {
  if (response.type === "opaqueredirect") {
    throw new ApiError("auth-proxy", "Sign-in expired", response.status);
  }
}

export async function fetchProtectedWithSessionRenewal(
  path: string,
  requestInit: RequestInit,
): Promise<Response> {
  const init: RequestInit = { redirect: "manual", ...requestInit };
  const firstFetch = fetch;
  let response: Response;
  try {
    response = await firstFetch(path, init);
  } catch (error) {
    if (!shouldRetryRejectedFetch(error, init)) throw rejectedProtectedFetch(error);
    await new Promise((resolve) => setTimeout(resolve, RESUME_NETWORK_RETRY_MS));
    if (init.signal?.aborted) throw rejectedProtectedFetch(error);
    try {
      response = await firstFetch(path, init);
    } catch (retryError) {
      throw rejectedProtectedFetch(retryError);
    }
  }
  rejectAuthProxyRedirect(response);
  if (response.status !== 401 && !response.redirected) {
    if (response.ok) clearSessionRecoveryGuard();
    return response;
  }

  try {
    await renewBrowserSession();
  } catch (error) {
    if (!isRenewalNetworkFailure(error)) attemptSessionExpiryNavigation();
    throw error;
  }
  try {
    const retryResponse = await fetch(path, init);
    rejectAuthProxyRedirect(retryResponse);
    if (retryResponse.status === 401 || retryResponse.redirected) {
      attemptSessionExpiryNavigation();
      throw new ApiError("stale-session", "HTTP 401", 401);
    }
    if (retryResponse.ok) clearSessionRecoveryGuard();
    return retryResponse;
  } catch (error) {
    if (error instanceof ApiError) throw error;
    throw rejectedProtectedFetch(error);
  }
}

async function getJson(
  path: string,
  timeoutMs: number = GET_REQUEST_TIMEOUT_MS,
  querySignal?: AbortSignal,
): Promise<unknown> {
  const response = await fetchProtectedWithSessionRenewal(path, getOptions(timeoutMs, querySignal));
  if (!response.ok) {
    throw new ApiError(classifyStatus(response.status), `HTTP ${response.status}`, response.status);
  }
  return readJson(response);
}

async function getJsonPreferringErrorBody(
  path: string,
  timeoutMs: number,
): Promise<unknown> {
  const response = await fetchProtectedWithSessionRenewal(path, getOptions(timeoutMs));
  if (!response.ok) {
    const payload = await readJson(response);
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
  return readJson(response);
}

export async function fetchCockpit(): Promise<BrowserCockpitView> {
  const response = await fetchProtectedWithSessionRenewal("/api/cockpit", cockpitGetOptions());
  if (!response.ok) {
    throw new ApiError(classifyStatus(response.status), `HTTP ${response.status}`, response.status);
  }
  return assertCockpit(await readJson(response));
}

export async function fetchDetail(handle: string): Promise<BrowserTaskDetail> {
  const value = await getJsonPreferringErrorBody(
    `/api/tasks/${encodeURIComponent(handle)}`,
    GET_REQUEST_TIMEOUT_MS,
  );
  return assertDetail(value);
}

export async function fetchTaskPullRequests(handle: string): Promise<PullRequestView[]> {
  const value = await getJsonPreferringErrorBody(
    `/api/tasks/${encodeURIComponent(handle)}/pull-requests`,
    DIFF_REQUEST_TIMEOUT_MS,
  );
  if (
    typeof value !== "object" ||
    value === null ||
    !("pull_requests" in value) ||
    !Array.isArray((value as { pull_requests: unknown }).pull_requests)
  ) {
    throw new ApiError("incompatible", "invalid pull-requests payload");
  }
  return (value as { pull_requests: PullRequestView[] }).pull_requests;
}

export async function fetchTaskDiff(
  handle: string,
  options: { pr?: number; local?: boolean } = {},
): Promise<TaskDiffView> {
  const params = new URLSearchParams();
  if (options.local) params.set("local", "1");
  else if (options.pr !== undefined) params.set("pr", String(options.pr));
  const query = params.toString();
  const path = `/api/tasks/${encodeURIComponent(handle)}/diff${query ? `?${query}` : ""}`;
  const value = await getJsonPreferringErrorBody(path, DIFF_REQUEST_TIMEOUT_MS);
  if (typeof value !== "object" || value === null || !("files" in value) || !("source" in value)) {
    throw new ApiError("incompatible", "invalid diff payload");
  }
  return value as TaskDiffView;
}
export async function fetchVersion(): Promise<VersionResponse> {
  const value = await getJson("/api/version");
  return value as VersionResponse;
}

export async function fetchPushVapidPublicKey(): Promise<PushVapidResponse> {
  const value = await getJson("/api/push/vapid");
  if (
    typeof value !== "object" ||
    value === null ||
    !("public_key" in value) ||
    typeof (value as PushVapidResponse).public_key !== "string"
  ) {
    throw new ApiError("incompatible", "invalid push vapid payload");
  }
  return value as PushVapidResponse;
}

export async function sendPushSubscribe(subscription: PushTestSubscription): Promise<void> {
  const { response, payload } = await postJson("/api/push/subscribe", {
    endpoint: subscription.endpoint,
    keys: subscription.keys,
  });
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
}

export async function sendPushUnsubscribe(
  endpoint?: string,
  options: { all?: boolean } = {},
): Promise<void> {
  const body = options.all
    ? { all: true }
    : endpoint
      ? { endpoint }
      : { all: true };
  const response = await fetchProtectedWithSessionRenewal("/api/push/subscribe", {
    method: "DELETE",
    headers: { ...AJAX_PROTECTED_HEADERS, "content-type": "application/json" },
    cache: "no-store",
    credentials: "same-origin",
    body: JSON.stringify(body),
  });
  const payload = await readJson(response);
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
}

export async function sendPushTest(subscription: PushTestSubscription): Promise<void> {
  const { response, payload } = await postJson("/api/push/test", subscription);
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
}

async function postJson(path: string, body: unknown): Promise<{ response: Response; payload: unknown }> {
  const response = await fetchProtectedWithSessionRenewal(path, {
    method: "POST",
    headers: { ...AJAX_PROTECTED_HEADERS, "content-type": "application/json" },
    cache: "no-store",
    credentials: "same-origin",
    body: JSON.stringify(body),
  });
  const payload = await readJson(response);
  return { response, payload };
}

function errorMessage(payload: unknown, fallback: string): string {
  if (
    typeof payload === "object" &&
    payload !== null &&
    "error" in payload &&
    typeof payload.error === "string"
  ) {
    return payload.error;
  }
  return fallback;
}

function operationErrorCode(payload: OperationResponse): string | null {
  return typeof payload.code === "string" && payload.code.length > 0 ? payload.code : null;
}

interface MutationResult {
  ok: boolean;
  response: OperationResponse;
  error?: ApiError;
}

async function postMutation(path: string, req: unknown): Promise<MutationResult> {
  const { response, payload: rawPayload } = await postJson(path, req);
  const payload = assertOperationResponse(rawPayload);
  if (response.ok) return { ok: true, response: payload };
  return {
    ok: false,
    response: payload,
    error: new ApiError(
      classifyStatus(response.status),
      payload.error || `HTTP ${response.status}`,
      response.status,
      payload,
      operationErrorCode(payload),
    ),
  };
}

export async function postOperation(req: OperationRequest): Promise<MutationResult> {
  return postMutation("/api/operations", req);
}

export async function startTask(req: StartTaskRequest): Promise<MutationResult> {
  return postMutation("/api/tasks", req);
}

export async function swapTaskAgent(
  handle: string,
  agent: string,
  model?: string,
): Promise<MutationResult> {
  return postMutation(`/api/tasks/${encodeURIComponent(handle)}`, {
    agent,
    ...(model ? { model } : {}),
  });
}

export interface TaskSandboxState {
  enabled: boolean;
  lockedByEnv: boolean;
}

function parseTaskSandbox(value: unknown): TaskSandboxState {
  if (
    typeof value !== "object" ||
    value === null ||
    typeof (value as TaskSandboxState).enabled !== "boolean" ||
    typeof (value as TaskSandboxState).lockedByEnv !== "boolean"
  ) {
    throw new ApiError("incompatible", "invalid sandbox payload");
  }
  const { enabled, lockedByEnv } = value as TaskSandboxState;
  return { enabled, lockedByEnv };
}

export async function fetchTaskSandbox(handle: string): Promise<TaskSandboxState> {
  const value = await getJsonPreferringErrorBody(
    `/api/tasks/${encodeURIComponent(handle)}/sandbox`,
    GET_REQUEST_TIMEOUT_MS,
  );
  return parseTaskSandbox(value);
}

export async function setTaskSandbox(handle: string, enabled: boolean): Promise<TaskSandboxState> {
  const { response, payload } = await postJson(`/api/tasks/${encodeURIComponent(handle)}/sandbox`, {
    enabled,
  });
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
  return parseTaskSandbox(payload);
}

export async function checkHealth(): Promise<boolean> {
  try {
    const response = await fetch("/api/health", getOptions());
    return response.ok;
  } catch {
    return false;
  }
}

async function peekVersion(): Promise<string | null> {
  try {
    const response = await fetchProtectedWithSessionRenewal("/api/version", getOptions());
    if (!response.ok) return null;
    const value = await readJson(response);
    if (
      typeof value === "object" &&
      value !== null &&
      "version" in value &&
      typeof (value as VersionResponse).version === "string"
    ) {
      return (value as VersionResponse).version;
    }
    return null;
  } catch {
    return null;
  }
}

export async function waitForServerRestart(options?: {
  timeoutMs?: number;
  pollMs?: number;
  previousVersion?: string | null;
}): Promise<boolean> {
  const timeoutMs = options?.timeoutMs ?? RESTART_TIMEOUT_MS;
  const pollMs = options?.pollMs ?? RESTART_POLL_MS;
  const previousVersion = options?.previousVersion ?? null;
  const deadline = Date.now() + timeoutMs;
  let restartObserved = false;
  let consecutiveHealthy = 0;

  while (Date.now() < deadline) {
    const healthy = await checkHealth();

    if (!healthy) {
      restartObserved = true;
      consecutiveHealthy = 0;
    } else if (!restartObserved) {
      if (previousVersion != null) {
        const current = await peekVersion();
        if (current !== null && current !== previousVersion) {
          restartObserved = true;
          consecutiveHealthy = 1;
        }
      }
    } else {
      consecutiveHealthy += 1;
      if (consecutiveHealthy >= 2) return true;
    }

    await new Promise((resolve) => setTimeout(resolve, pollMs));
  }
  return false;
}

export async function restartServer(): Promise<OperationResponse> {
  const { response, payload: rawPayload } = await postJson("/api/server/restart", {});
  const payload = assertOperationResponse(rawPayload);
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      payload.error || `HTTP ${response.status}`,
      response.status,
      payload,
      operationErrorCode(payload),
    );
  }
  return payload;
}

export async function fetchUpdateOverview(): Promise<UpdateOverview> {
  const value = await getJsonPreferringErrorBody("/api/update", UPDATE_CHECK_TIMEOUT_MS);
  if (typeof value !== "object" || value === null || !("status" in value)) {
    throw new ApiError("incompatible", "invalid update payload");
  }
  return value as UpdateOverview;
}

export async function startUpdate(channel: UpdateChannel): Promise<void> {
  const { response, payload } = await postJson("/api/update", { channel });
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
}


export async function fetchCursorAuthStatus(): Promise<CursorAuthStatus> {
  const value = await getJson("/api/cursor/auth");
  return value as CursorAuthStatus;
}

export async function fetchAgentAuthStatus(): Promise<AgentAuthReport> {
  const value = await getJson("/api/agent-auth");
  return value as AgentAuthReport;
}

export async function fetchCursorLoginPhase(): Promise<CursorLoginPhase> {
  const value = await getJson("/api/cursor/auth/login");
  return value as CursorLoginPhase;
}

async function postCursorLogin(path: string): Promise<CursorLoginPhase> {
  const { response, payload } = await postJson(path, {});
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
  return payload as CursorLoginPhase;
}

export async function startCursorLogin(): Promise<CursorLoginPhase> {
  return postCursorLogin("/api/cursor/auth/login");
}

export async function cancelCursorLogin(): Promise<CursorLoginPhase> {
  return postCursorLogin("/api/cursor/auth/login/cancel");
}

export async function fetchDevDeploy(querySignal?: AbortSignal): Promise<DevDeployResponse> {
  const value = await getJson("/api/dev-deploy", GET_REQUEST_TIMEOUT_MS, querySignal);
  return value as DevDeployResponse;
}

export async function startDevDeploy(taskHandle: string): Promise<DevDeployResponse> {
  const { response, payload } = await postJson("/api/dev-deploy", {
    task_handle: taskHandle,
  });
  const body = payload as DevDeployResponse;
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      body.error || `HTTP ${response.status}`,
      response.status,
    );
  }
  return body;
}

export function createTerminalClientId(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function taskTerminalWebSocketUrl(
  handle: string,
  seedHistory = true,
  clientId?: string,
): string {
  const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
  const base = `${protocol}//${window.location.host}/api/tasks/${encodeURIComponent(handle)}/terminal`;
  const params = new URLSearchParams();
  if (clientId) params.set("client", clientId);
  if (!seedHistory) params.set("seed", "0");
  const query = params.toString();
  return query ? `${base}?${query}` : base;
}

export function openTaskTerminalSocket(
  handle: string,
  seedHistory = true,
  clientId?: string,
): WebSocket {
  return new WebSocket(taskTerminalWebSocketUrl(handle, seedHistory, clientId));
}

export type BrowserMode = "headless" | "headed";
export type BrowserViewport = "mobile" | "desktop";

export interface BrowserSettings {
  mode: BrowserMode;
  viewport: BrowserViewport;
}

function parseBrowserSettings(value: unknown): BrowserSettings {
  if (typeof value !== "object" || value === null) {
    throw new ApiError("incompatible", "invalid browser settings payload");
  }
  const record = value as Record<string, unknown>;
  const mode = record.mode;
  const viewport = record.viewport;
  if (mode !== "headless" && mode !== "headed") {
    throw new ApiError("incompatible", "invalid browser settings payload");
  }
  if (viewport !== "mobile" && viewport !== "desktop") {
    throw new ApiError("incompatible", "invalid browser settings payload");
  }
  return { mode, viewport };
}

export async function fetchBrowserSettings(): Promise<BrowserSettings> {
  const value = await getJsonPreferringErrorBody("/api/browser/settings", GET_REQUEST_TIMEOUT_MS);
  return parseBrowserSettings(value);
}

export async function updateBrowserSettings(
  patch: Partial<Pick<BrowserSettings, "mode" | "viewport">>,
): Promise<BrowserSettings> {
  const { response, payload } = await postJson("/api/browser/settings", patch);
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
  return parseBrowserSettings(payload);
}

export async function restartBrowser(): Promise<void> {
  const { response, payload } = await postJson("/api/browser/restart", {});
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
}

export async function resetBrowserProfile(): Promise<void> {
  const { response, payload } = await postJson("/api/browser/reset-profile", {});
  if (!response.ok) {
    throw new ApiError(
      classifyStatus(response.status),
      errorMessage(payload, `HTTP ${response.status}`),
      response.status,
    );
  }
}
