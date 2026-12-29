import {
  assertCockpit,
  assertDetail,
  assertOperationResponse,
} from "./contracts";
import { RESTART_POLL_MS, RESTART_TIMEOUT_MS, UPDATE_CHECK_TIMEOUT_MS, GET_REQUEST_TIMEOUT_MS, DIFF_REQUEST_TIMEOUT_MS } from "./polling";
import { reloadCockpitDocument } from "./reloadCockpitDocument";
import { rememberSignInReturn } from "./signInReturn";
import {
  ApiError,
  type ApiErrorKind,
  type BrowserCockpitView,
  type BrowserTaskDetail,
  type DelegateRunView,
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

export interface AgentAuthStatus {
  harness: "claude" | "codex" | "cursor" | "pi";
  installed: boolean;
  signedIn: boolean | null;
  detail: string | null;
  version: string | null;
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

const AJAX_FOREGROUND_HEADER = "X-Ajax-Foreground";

export const AJAX_PROTECTED_HEADERS = { "X-Requested-With": "XMLHttpRequest" };

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function protectedInit(init: RequestInit = {}): RequestInit {
  return {
    cache: "no-store",
    credentials: "same-origin",
    headers: { ...AJAX_PROTECTED_HEADERS },
    ...init,
  };
}

function getOptions(timeoutMs: number = GET_REQUEST_TIMEOUT_MS, querySignal?: AbortSignal): RequestInit {
  const signal = querySignal
    ? AbortSignal.any([AbortSignal.timeout(timeoutMs), querySignal])
    : AbortSignal.timeout(timeoutMs);
  return protectedInit({ signal });
}

function documentIsForeground(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "visible";
}

function cockpitGetOptions(timeoutMs: number = GET_REQUEST_TIMEOUT_MS): RequestInit {
  const options = getOptions(timeoutMs);
  if (!documentIsForeground()) return options;
  return { ...options, headers: { ...AJAX_PROTECTED_HEADERS, [AJAX_FOREGROUND_HEADER]: "1" } };
}

function sessionRenewOptions(): RequestInit {
  return protectedInit({ method: "POST", redirect: "manual", signal: AbortSignal.timeout(GET_REQUEST_TIMEOUT_MS) });
}

let browserSessionRenewal: Promise<void> | null = null;

const SESSION_RECOVERY_GUARD_KEY = "ajax.pwa.session-expiry-recovered";
let sessionExpiryNavigationStarted = false;

function claimSessionRecovery(): boolean {
  try {
    if (sessionStorage.getItem(SESSION_RECOVERY_GUARD_KEY)) return true;
    sessionStorage.setItem(SESSION_RECOVERY_GUARD_KEY, "1");
  } catch {
    return false;
  }
  return false;
}

function clearSessionRecoveryGuard(): void {
  sessionExpiryNavigationStarted = false;
  try {
    if (sessionStorage.getItem(SESSION_RECOVERY_GUARD_KEY)) sessionStorage.removeItem(SESSION_RECOVERY_GUARD_KEY);
  } catch {
    return;
  }
}

export function navigateToSignIn(): boolean {
  rememberSignInReturn(window.location.hash);
  return reloadCockpitDocument();
}

export function attemptSessionExpiryNavigation(): boolean {
  if (sessionExpiryNavigationStarted) return false;
  if (claimSessionRecovery()) return false;
  sessionExpiryNavigationStarted = true;
  if (!navigateToSignIn()) {
    sessionExpiryNavigationStarted = false;
    return false;
  }
  return true;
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
      const response = await fetch("/api/session", sessionRenewOptions()).catch((error) => {
        throw rejectedProtectedFetch(error);
      });
      rejectAuthProxyRedirect(response);
      if (response.status === 401) {
        throw new ApiError("auth-proxy", "Sign-in expired", 401);
      }
      if (!response.ok) {
        throw new ApiError("stale-session", `HTTP ${response.status}`, response.status);
      }
      const payload = await readJson(response);
      if (!(isObject(payload) && payload.ok === true)) {
        throw new ApiError("stale-session", errorMessage(payload, "browser session renewal failed"), response.status);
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
    response = await firstFetch(path, init).catch((retryError) => {
      throw rejectedProtectedFetch(retryError);
    });
  }
  rejectAuthProxyRedirect(response);
  if (response.status !== 401 && !response.redirected) {
    if (response.ok) clearSessionRecoveryGuard();
    return response;
  }

  await renewBrowserSession().catch((error) => {
    if (!isRenewalNetworkFailure(error)) attemptSessionExpiryNavigation();
    throw error;
  });
  const retryResponse = await fetch(path, init).catch((error) => {
    if (error instanceof ApiError) throw error;
    throw rejectedProtectedFetch(error);
  });
  rejectAuthProxyRedirect(retryResponse);
  if (retryResponse.status === 401 || retryResponse.redirected) {
    attemptSessionExpiryNavigation();
    throw new ApiError("stale-session", "HTTP 401", 401);
  }
  if (retryResponse.ok) clearSessionRecoveryGuard();
  return retryResponse;
}

function errorMessage(payload: unknown, fallback: string): string {
  return isObject(payload) && typeof payload.error === "string" ? payload.error : fallback;
}

function httpError(response: Response, payload?: unknown): ApiError {
  return new ApiError(classifyStatus(response.status), errorMessage(payload, `HTTP ${response.status}`), response.status);
}

function requireObject(value: unknown, message: string): Record<string, unknown> {
  if (!isObject(value)) throw new ApiError("incompatible", message);
  return value;
}

async function getJson(
  path: string,
  timeoutMs: number = GET_REQUEST_TIMEOUT_MS,
  querySignal?: AbortSignal,
): Promise<unknown> {
  const response = await fetchProtectedWithSessionRenewal(path, getOptions(timeoutMs, querySignal));
  if (!response.ok) throw httpError(response);
  return readJson(response);
}

async function getJsonPreferringErrorBody(path: string, timeoutMs: number): Promise<unknown> {
  const response = await fetchProtectedWithSessionRenewal(path, getOptions(timeoutMs));
  if (!response.ok) throw httpError(response, await readJson(response));
  return readJson(response);
}

export async function fetchCockpit(): Promise<BrowserCockpitView> {
  const response = await fetchProtectedWithSessionRenewal("/api/cockpit", cockpitGetOptions());
  if (!response.ok) throw httpError(response);
  return assertCockpit(await readJson(response));
}

export async function fetchDetail(handle: string): Promise<BrowserTaskDetail> {
  const value = await getJsonPreferringErrorBody(`/api/tasks/${encodeURIComponent(handle)}`, GET_REQUEST_TIMEOUT_MS);
  return assertDetail(value);
}

export async function fetchTaskPullRequests(handle: string): Promise<PullRequestView[]> {
  const value = requireObject(
    await getJsonPreferringErrorBody(`/api/tasks/${encodeURIComponent(handle)}/pull-requests`, DIFF_REQUEST_TIMEOUT_MS),
    "invalid pull-requests payload",
  );
  if (!Array.isArray(value.pull_requests)) {
    throw new ApiError("incompatible", "invalid pull-requests payload");
  }
  return value.pull_requests as PullRequestView[];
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
  const value = requireObject(await getJsonPreferringErrorBody(path, DIFF_REQUEST_TIMEOUT_MS), "invalid diff payload");
  if (!("files" in value && "source" in value)) {
    throw new ApiError("incompatible", "invalid diff payload");
  }
  return value as unknown as TaskDiffView;
}

export async function fetchVersion(): Promise<VersionResponse> {
  return (await getJson("/api/version")) as VersionResponse;
}

interface HealthWorst {
  handle: string | null;
  ms: number;
  ok: boolean;
  at_unix_ms: number;
}

export interface HealthStage {
  name: "create" | "agent_start" | "open";
  budget_ms: number;
  count: number;
  last_ms: number | null;
  p50_ms: number | null;
  p95_ms: number | null;
  failures: number;
  unhealthy: boolean;
  reason: string | null;
  worst: HealthWorst | null;
}

export interface HealthApiGroup {
  group: string;
  count: number;
  p50_ms: number;
  p95_ms: number;
  errors: number;
  unhealthy: boolean;
}

interface HealthStatus {
  healthy: boolean;
  stages: HealthStage[];
  api: HealthApiGroup[];
}

export async function fetchHealthStatus(): Promise<{ report: HealthStatus; rttMs: number }> {
  const startedAt = performance.now();
  const value = await getJson("/api/health/status");
  return { report: value as HealthStatus, rttMs: Math.round(performance.now() - startedAt) };
}

export async function fetchPushVapidPublicKey(): Promise<PushVapidResponse> {
  const value = requireObject(await getJson("/api/push/vapid"), "invalid push vapid payload");
  if (typeof value.public_key !== "string") {
    throw new ApiError("incompatible", "invalid push vapid payload");
  }
  return value as unknown as PushVapidResponse;
}

export async function sendPushSubscribe(subscription: PushTestSubscription): Promise<void> {
  await postJsonOk("/api/push/subscribe", {
    endpoint: subscription.endpoint,
    keys: subscription.keys,
  });
}

export async function sendPushUnsubscribe(
  endpoint?: string,
  options: { all?: boolean } = {},
): Promise<void> {
  const body = options.all || !endpoint ? { all: true } : { endpoint };
  await postJsonOk("/api/push/subscribe", body, "DELETE");
}

export async function sendPushTest(subscription: PushTestSubscription): Promise<void> {
  await postJsonOk("/api/push/test", subscription);
}

async function postJson(
  path: string,
  body: unknown,
  method = "POST",
): Promise<{ response: Response; payload: unknown }> {
  const response = await fetchProtectedWithSessionRenewal(
    path,
    protectedInit({
      method,
      headers: { ...AJAX_PROTECTED_HEADERS, "content-type": "application/json" },
      body: JSON.stringify(body),
    }),
  );
  const payload = await readJson(response);
  return { response, payload };
}

async function postJsonOk(path: string, body: unknown, method = "POST"): Promise<unknown> {
  const { response, payload } = await postJson(path, body, method);
  if (!response.ok) throw httpError(response, payload);
  return payload;
}

function operationErrorCode(payload: OperationResponse): string | null {
  return typeof payload.code === "string" && payload.code.length > 0 ? payload.code : null;
}

interface MutationResult {
  ok: boolean;
  response: OperationResponse;
  error?: ApiError;
}

function operationError(response: Response, payload: OperationResponse): ApiError {
  return new ApiError(
    classifyStatus(response.status),
    payload.error || `HTTP ${response.status}`,
    response.status,
    payload,
    operationErrorCode(payload),
  );
}

async function postMutation(path: string, req: unknown): Promise<MutationResult> {
  const { response, payload: rawPayload } = await postJson(path, req);
  const payload = assertOperationResponse(rawPayload);
  if (response.ok) return { ok: true, response: payload };
  return { ok: false, response: payload, error: operationError(response, payload) };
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
  const { enabled, lockedByEnv } = requireObject(value, "invalid sandbox payload");
  if (typeof enabled !== "boolean" || typeof lockedByEnv !== "boolean") {
    throw new ApiError("incompatible", "invalid sandbox payload");
  }
  return { enabled, lockedByEnv };
}

export async function fetchTaskSandbox(handle: string): Promise<TaskSandboxState> {
  const value = await getJsonPreferringErrorBody(`/api/tasks/${encodeURIComponent(handle)}/sandbox`, GET_REQUEST_TIMEOUT_MS);
  return parseTaskSandbox(value);
}

export interface DelegateRunArtifacts {
  prompt?: string;
  message?: string;
  error?: string;
  apply?: { files?: string[] | null; conflict_files?: string[] | null } | null;
}

export type TaskRunView = Omit<DelegateRunView, "artifacts"> & {
  access?: "write" | "read-only" | null;
  group_id?: string | null;
  group_title?: string | null;
  apply_state?: "pending" | "applied" | "conflict" | null;
  artifacts?: DelegateRunArtifacts | null;
};

async function fetchTaskRunsWithQuery(handle: string, query: string): Promise<TaskRunView[]> {
  const value = await getJsonPreferringErrorBody(
    `/api/tasks/${encodeURIComponent(handle)}/runs${query}`,
    GET_REQUEST_TIMEOUT_MS,
  );
  if (typeof value !== "object" || value === null) return [];
  const runs = (value as { runs?: unknown }).runs;
  return Array.isArray(runs) ? (runs as TaskRunView[]) : [];
}

export async function fetchTaskRuns(handle: string): Promise<TaskRunView[]> {
  return fetchTaskRunsWithQuery(handle, "");
}

export async function fetchFinishedTaskRuns(handle: string): Promise<TaskRunView[]> {
  return fetchTaskRunsWithQuery(handle, "?finished=1");
}

async function mutateTaskRun(handle: string, runId: string, action: "apply" | "cancel"): Promise<TaskRunView> {
  const payload = requireObject(
    await postJsonOk(`/api/tasks/${encodeURIComponent(handle)}/runs/${encodeURIComponent(runId)}/${action}`, {}),
    "invalid task run payload",
  );
  if (payload.ok === false) {
    throw new ApiError("http", typeof payload.error === "string" && payload.error ? payload.error : "task run action failed");
  }
  return payload.run as TaskRunView;
}

export async function applyTaskRun(handle: string, runId: string): Promise<TaskRunView> {
  return mutateTaskRun(handle, runId, "apply");
}

export async function cancelTaskRun(handle: string, runId: string): Promise<TaskRunView> {
  return mutateTaskRun(handle, runId, "cancel");
}

export async function setTaskSandbox(handle: string, enabled: boolean): Promise<TaskSandboxState> {
  const payload = await postJsonOk(`/api/tasks/${encodeURIComponent(handle)}/sandbox`, { enabled });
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
    if (!isObject(value) || !("version" in value)) return null;
    return typeof value.version === "string" ? value.version : null;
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
    } else if (restartObserved) {
      consecutiveHealthy += 1;
      if (consecutiveHealthy >= 2) return true;
    } else if (previousVersion != null) {
      const current = await peekVersion();
      if (current !== null && current !== previousVersion) {
        restartObserved = true;
        consecutiveHealthy = 1;
      }
    }

    await new Promise((resolve) => setTimeout(resolve, pollMs));
  }
  return false;
}

export async function restartServer(): Promise<OperationResponse> {
  const { response, payload: rawPayload } = await postJson("/api/server/restart", {});
  const payload = assertOperationResponse(rawPayload);
  if (!response.ok) throw operationError(response, payload);
  return payload;
}

export async function fetchUpdateOverview(): Promise<UpdateOverview> {
  const value = requireObject(await getJsonPreferringErrorBody("/api/update", UPDATE_CHECK_TIMEOUT_MS), "invalid update payload");
  if (!("status" in value)) throw new ApiError("incompatible", "invalid update payload");
  return value as unknown as UpdateOverview;
}

export async function startUpdate(channel: UpdateChannel): Promise<void> {
  await postJsonOk("/api/update", { channel });
}

export async function fetchAgentAuthStatus(): Promise<AgentAuthReport> {
  return (await getJson("/api/agent-auth")) as AgentAuthReport;
}

export async function fetchCursorLoginPhase(): Promise<CursorLoginPhase> {
  return (await getJson("/api/cursor/auth/login")) as CursorLoginPhase;
}

async function postCursorLogin(path: string): Promise<CursorLoginPhase> {
  return (await postJsonOk(path, {})) as CursorLoginPhase;
}

export async function startCursorLogin(): Promise<CursorLoginPhase> {
  return postCursorLogin("/api/cursor/auth/login");
}

export async function cancelCursorLogin(): Promise<CursorLoginPhase> {
  return postCursorLogin("/api/cursor/auth/login/cancel");
}

export type ClaudeLoginTarget = "sandbox" | "host";

type ClaudeLoginPhase =
  | { phase: "idle" }
  | { phase: "starting"; target: ClaudeLoginTarget }
  | { phase: "waiting"; target: ClaudeLoginTarget; url: string }
  | { phase: "verifying"; target: ClaudeLoginTarget }
  | { phase: "succeeded"; target: ClaudeLoginTarget }
  | { phase: "failed"; target: ClaudeLoginTarget; message: string };

export type ClaudeLoginState = ClaudeLoginPhase & { targets: ClaudeLoginTarget[] };

export async function fetchClaudeLogin(): Promise<ClaudeLoginState> {
  return (await getJson("/api/claude/auth/login")) as ClaudeLoginState;
}

export async function startClaudeLogin(target: ClaudeLoginTarget): Promise<ClaudeLoginState> {
  return (await postJsonOk("/api/claude/auth/login", { target })) as ClaudeLoginState;
}

export async function submitClaudeLoginCode(code: string): Promise<ClaudeLoginState> {
  return (await postJsonOk("/api/claude/auth/login/code", { code })) as ClaudeLoginState;
}

export async function cancelClaudeLogin(): Promise<ClaudeLoginState> {
  return (await postJsonOk("/api/claude/auth/login/cancel", {})) as ClaudeLoginState;
}

export async function fetchDevDeploy(querySignal?: AbortSignal): Promise<DevDeployResponse> {
  return (await getJson("/api/dev-deploy", GET_REQUEST_TIMEOUT_MS, querySignal)) as DevDeployResponse;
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
