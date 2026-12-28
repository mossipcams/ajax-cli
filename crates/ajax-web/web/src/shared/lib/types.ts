export type TaskStatus = "running" | "waiting" | "idle" | "error" | "unknown";

export type ConnectionState =
  | "connected"
  | "checking"
  | "reconnecting"
  | "disconnected"
  | "backend unreachable"
  | "stale session"
  | "sign-in expired";

export type RouteKind = "dashboard" | "project" | "task" | "diff" | "settings" | "session" | "training";

export interface PullRequestView {
  number: number;
  title: string;
  url: string;
  state: string;
  head_ref: string;
  head_sha: string | null;
}

interface DiffHunkView {
  header: string;
  lines: string[];
}

type DiffFileRole = "signal" | "noise";

export interface DiffFileView {
  path: string;
  status: string;
  additions: number;
  deletions: number;
  role: DiffFileRole;
  hunks: DiffHunkView[];
}

interface DiffTotalsView {
  files: number;
  signal: number;
  noise: number;
  additions: number;
  deletions: number;
}

export type DiffFlagKind =
  | "deleted_test"
  | "secret_pattern"
  | "permission_widen"
  | "dependency_manifest"
  | "deleted_check_path";

type DiffFlagSeverity = "info" | "warn" | "critical";

export interface DiffFlagView {
  kind: DiffFlagKind;
  severity: DiffFlagSeverity;
  path: string;
}

export interface DiffJudgmentView {
  totals: DiffTotalsView;
  reading_order: string[];
  flags: DiffFlagView[];
}

export interface TaskDiffView {
  source: string;
  pr: PullRequestView | null;
  files: DiffFileView[];
  fell_back_from_pr?: number | null;
  judgment: DiffJudgmentView;
}

export interface WebAction {
  action: string;
  label: string;
  destructive: boolean;
  confirmation_required: boolean;
}

export interface RepoSummary {
  name: string;
  attention_items?: number;
  [key: string]: unknown;
}

interface ReposResponse {
  repos: RepoSummary[];
}

interface AnnotationItem {
  task_handle: string;
  severity: number;
  [key: string]: unknown;
}

interface InboxResponse {
  items: AnnotationItem[];
}

interface BrowserBackend {
  authority: string;
  control_enabled: boolean;
  warning?: string | null;
}

type AttentionBand = "needs-you" | "review" | "active" | "idle";

export type CockpitDelegateState =
  | "queued"
  | "running"
  | "completed"
  | "failed"
  | "cancelled";

export interface BrowserCockpitDelegate {
  run_id: string;
  session_handle: string;
  label: string;
  group_id: string | null;
  state: CockpitDelegateState;
  updated_unix_ms: number;
}

export interface BrowserTaskCardGit {
  unpushed_commits: number;
  dirty: boolean;
}

export interface BrowserTaskCard {
  id: string;
  qualified_handle: string;
  repo: string;
  title: string;
  status: TaskStatus;
  status_explanation?: string | null;
  last_reply?: string | null;
  attention?: AttentionBand;
  last_activity_unix_secs: number;
  actions: WebAction[];
  session_capable?: boolean;
  git?: BrowserTaskCardGit | null;
  delegates?: BrowserCockpitDelegate[];
}

export interface BrowserCockpitView {
  backend: BrowserBackend;
  repos: ReposResponse;
  cards: BrowserTaskCard[];
  inbox: InboxResponse;
}

interface GitStatus {
  unpushed_commits?: number;
  dirty?: boolean;
  [key: string]: unknown;
}

interface TmuxStatus {
  [key: string]: unknown;
}

interface BrowserAgentAttempt {
  started_unix_secs: number;
  completed_unix_secs?: number | null;
  outcome: string;
}

export interface DelegateRunView {
  run_id: string;
  task_handle: string;
  session_handle: string;
  harness: string;
  model: string;
  state: "queued" | "running" | "completed" | "failed" | "cancelled";
  isolation: string;
  report_path?: string | null;
  scope: string[];
  artifacts: { prompt?: string; message?: string; error?: string };
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface BrowserTaskDetail {
  qualified_handle: string;
  repo: string;
  title: string;
  branch: string;
  base_branch: string;
  worktree_path: string;
  tmux_session: string;
  lifecycle: string;
  agent: string;
  agent_status: string;
  ci_agent_delivery?: {
    notification_id: string;
    status: "queued" | "accepted" | "error";
    detail?: string | null;
  } | null;
  status: TaskStatus;
  status_explanation?: string | null;
  runtime_observation_error?: string | null;
  actions: WebAction[];
  live_status_kind?: string | null;
  live_status_summary?: string | null;
  agent_activity?: string | null;
  git?: GitStatus | null;
  tmux?: TmuxStatus | null;
  annotations: string[];
  created_unix_secs: number;
  last_activity_unix_secs: number;
  agent_attempts: BrowserAgentAttempt[];
  session_capable?: boolean;
  parent_handle?: string | null;
  run?: DelegateRunView | null;
}

export interface StartTaskRequest {
  repo: string;
  title: string;
  agent: string;
  request_id: string;
  orchestration_chat?: boolean;
  model?: string;
}

export interface OperationRequest {
  task_handle: string;
  action: string;
  request_id: string;
  confirmed?: boolean;
}

export interface OperationResponse {
  ok?: boolean;
  request_id?: string;
  state_changed?: boolean;
  cockpit?: BrowserCockpitView;
  output?: string | null;
  error?: string | null;
  code?: string | null;
  restarting?: boolean;
}

export interface VersionResponse {
  version: string;
  commit?: string | null;
  channel?: string | null;
  profile?: string | null;
}

export type UpdateChannel = "release" | "dev";

export type UpdatePhase =
  | "idle"
  | "checking"
  | "downloading"
  | "verifying"
  | "installing"
  | "restarting"
  | "rolling_back"
  | "succeeded"
  | "failed"
  | "rolled_back";

export interface InstalledBuild {
  version: string;
  channel: string;
  commit: string | null;
}

export interface UpdateStatus {
  phase: UpdatePhase;
  channel: UpdateChannel | null;
  message: string | null;
}

export interface UpdateOverview {
  installed: InstalledBuild | null;
  available: { version: string; tag: string } | null;
  update_available: boolean;
  check_error: string | null;
  status: UpdateStatus;
}

export interface PushVapidResponse {
  public_key: string;
}

export interface PushTestSubscription {
  endpoint: string;
  keys: {
    p256dh: string;
    auth: string;
  };
  delay_ms?: number;
}

type DevDeployPhase =
  | "ready_to_deploy"
  | "building"
  | "restarting"
  | "dev_ready"
  | "failed";

interface DevSlotOccupant {
  task_handle: string;
  title: string;
  branch: string;
  commit_sha: string;
  dirty: boolean;
  deployed_at_unix_secs: number;
}

export interface DevDeployStatus {
  phase: DevDeployPhase;
  phase_label: string;
  shared_slot: boolean;
  active: boolean;
  error?: string | null;
  occupant?: DevSlotOccupant | null;
}

export interface DevDeployResponse {
  ok: boolean;
  deploy: DevDeployStatus;
  message?: string;
  error?: string;
}

export type ApiErrorKind =
  | "network"
  | "http"
  | "conflict"
  | "terminal"
  | "rate-limit"
  | "stale-session"
  | "auth-proxy"
  | "incompatible";

export class ApiError extends Error {
  readonly kind: ApiErrorKind;
  readonly status: number | null;
  readonly body: OperationResponse | null;
  readonly code: string | null;
  constructor(
    kind: ApiErrorKind,
    message: string,
    status: number | null = null,
    body: OperationResponse | null = null,
    code: string | null = null,
  ) {
    super(message);
    this.name = "ApiError";
    this.kind = kind;
    this.status = status;
    this.body = body;
    this.code = code;
  }
}

export type RemoteResource<T> =
  | { status: "loading"; data: null; error: null }
  | { status: "ready"; data: T; error: null }
  | { status: "stale"; data: T; error: ApiError }
  | { status: "error"; data: null; error: ApiError };
