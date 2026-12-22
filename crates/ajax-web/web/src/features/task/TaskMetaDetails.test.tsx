import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import TaskMetaDetails, { humanizeTaskAnnotation } from "./TaskMetaDetails";
import type { BrowserTaskDetail } from "@/shared/lib/types";

const stylesSource = readOrderedStylesSource(
  join(dirname(fileURLToPath(import.meta.url)), "../.."),
);

const fetchDevDeploy = vi.fn();
const copyText = vi.fn();

vi.mock("@/shared/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/shared/lib/api")>();
  return {
    ...actual,
    fetchDevDeploy: (...args: unknown[]) => fetchDevDeploy(...args),
  };
});

vi.mock("@/shared/lib/clipboard", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/shared/lib/clipboard")>();
  return {
    ...actual,
    copyText: (...args: unknown[]) => copyText(...args),
  };
});

beforeEach(() => {
  fetchDevDeploy.mockReset();
  copyText.mockReset();
});

afterEach(() => vi.restoreAllMocks());

function detail(overrides: Partial<BrowserTaskDetail> = {}): BrowserTaskDetail {
  return {
    qualified_handle: "web/fix-login",
    repo: "web",
    title: "Fix login",
    branch: "ajax/fix-login",
    base_branch: "main",
    worktree_path: "/repo/web__worktrees/ajax-fix-login",
    tmux_session: "ajax-web-fix-login",
    lifecycle: "Reviewable",
    agent: "Codex",
    agent_status: "Idle",
    status: "waiting",
    status_explanation: "Ready for review",
    actions: [{ action: "review", label: "Review", destructive: false, confirmation_required: false }],
    live_status_kind: "WaitingForApproval",
    live_status_summary: "waiting",
    annotations: [],
    created_unix_secs: 0,
    last_activity_unix_secs: 0,
    agent_attempts: [],
    ...overrides,
  };
}

describe("TaskMetaDetails", () => {
  it("reports copy success and failure for copyable fields", async () => {
    copyText.mockResolvedValueOnce(true).mockResolvedValueOnce(false);
    const onResult = vi.fn();
    render(<TaskMetaDetails detail={detail()} embedded onResult={onResult} />);

    const copyButtons = screen.getAllByRole("button", { name: "Copy" });
    fireEvent.click(copyButtons[0]);
    await waitFor(() => expect(onResult).toHaveBeenCalledWith("Copied branch", null, false));

    fireEvent.click(copyButtons[1]);
    await waitFor(() => expect(onResult).toHaveBeenLastCalledWith("Copy failed", null, true));
    expect(copyText).toHaveBeenNthCalledWith(1, "ajax/fix-login");
    expect(copyText).toHaveBeenNthCalledWith(2, "/repo/web__worktrees/ajax-fix-login");
  });

  it("renders created and last-activity relative times in task details", () => {
    const now = Math.floor(Date.now() / 1000);
    render(
      <TaskMetaDetails
        detail={detail({
          created_unix_secs: now - 2 * 86400,
          last_activity_unix_secs: now - 5 * 60,
        })}
      />,
    );
    expect(screen.getByText("2d ago")).toBeInTheDocument();
    expect(screen.getByText("5m ago")).toBeInTheDocument();
  });

  it("does not label open attempts in progress when runtime is no longer running (#1842)", () => {
    const now = Math.floor(Date.now() / 1000);
    const started = now - 11 * 60;
    render(
      <TaskMetaDetails
        detail={detail({
          agent_status: "Done",
          last_activity_unix_secs: now - 60,
          agent_attempts: [
            { started_unix_secs: started, completed_unix_secs: null, outcome: "Running" },
          ],
        })}
      />,
    );
    const attempts = screen.getByTestId("agent-attempts");
    expect(attempts.textContent).toContain("Running");
    expect(attempts.textContent).not.toContain("in progress");
    expect(attempts.textContent).toMatch(/10m|11m/);
  });

  it("lists agent attempts with outcome, duration, and spaced relative time", () => {
    const now = Math.floor(Date.now() / 1000);
    render(
      <TaskMetaDetails
        detail={detail({
          agent_attempts: [
            { started_unix_secs: now - 600, completed_unix_secs: now - 480, outcome: "completed" },
            { started_unix_secs: now - 300, completed_unix_secs: null, outcome: "running" },
            {
              started_unix_secs: now - 2 * 3600,
              completed_unix_secs: null,
              outcome: "Running",
            },
          ],
        })}
      />,
    );
    const attempts = screen.getByTestId("agent-attempts");
    expect(attempts.textContent).toContain("completed");
    expect(attempts.textContent).toContain("2m");
    expect(attempts.textContent).toContain("running");
    expect(attempts.textContent).toMatch(/Running\s+2h ago/);
    expect(attempts.textContent).not.toContain("Running2h");
    expect(screen.getByRole("heading", { name: /attempts/i })).toBeInTheDocument();
  });

  it("lists annotations when the task carries notes", () => {
    render(
      <TaskMetaDetails detail={detail({ annotations: ["needs rebase", "check CI"] })} />,
    );
    expect(screen.getByTestId("task-annotations").textContent).toContain("needs rebase");
    expect(screen.getByTestId("task-annotations").textContent).toContain("check CI");
  });

  it("humanizes Rust Debug annotation strings for operator notes", () => {
    render(
      <TaskMetaDetails
        detail={detail({
          annotations: [
            "Annotation { kind: NeedsMe, severity: 1, evidence: LiveStatus(WaitingForApproval), suggests: Resume }",
            "Annotation { kind: Reviewable, severity: 3, evidence: Lifecycle(Reviewable), suggests: Review }",
          ],
        })}
      />,
    );
    const notes = screen.getByTestId("task-annotations");
    expect(notes).toHaveTextContent("waiting for approval");
    expect(notes).toHaveTextContent("reviewable · reviewable");
    expect(notes.textContent).not.toContain("Annotation {");
  });

  it("returns null for blank annotation strings", () => {
    expect(humanizeTaskAnnotation("   ")).toBeNull();
  });

  it("omits the annotations block when the task has none", () => {
    render(<TaskMetaDetails detail={detail()} />);
    expect(screen.queryByTestId("task-annotations")).not.toBeInTheDocument();
  });

  it("does not render the harness switch inside task details", () => {
    render(<TaskMetaDetails detail={detail({ agent: "cursor" })} />);
    expect(screen.queryByTestId("harness-swap")).not.toBeInTheDocument();
  });

  it("uses sentence-case labels and a shrinkable detail grid", () => {
    const dtBlock = stylesSource.match(/\.detail-grid dt\s*\{([\s\S]*?)\}/);
    expect(dtBlock).not.toBeNull();
    expect(dtBlock![1]).not.toMatch(/text-transform:\s*uppercase/);

    const gridBlock = stylesSource.match(/\.detail-grid\s*\{([\s\S]*?)\}/);
    expect(gridBlock).not.toBeNull();
    expect(gridBlock![1]).toMatch(/grid-template-columns:\s*[^;]*minmax\s*\(\s*0\s*,/);
    expect(gridBlock![1]).not.toMatch(/grid-template-columns:\s*\d+px\s+1fr/);
  });

  it("flattens task details into one detail grid without group labels", () => {
    render(<TaskMetaDetails detail={detail()} />);
    expect(screen.queryAllByText(/^Branch$/)).toHaveLength(1);
    expect(screen.queryByText(/^Agent$/)).toBeNull();
    expect(screen.queryByText(/^Activity$/)).toBeNull();
  });

  it("renders embedded task metadata without the footer disclosure wrapper", () => {
    render(<TaskMetaDetails detail={detail()} embedded hideBranch />);
    expect(screen.queryByRole("group")).not.toBeInTheDocument();
    expect(screen.getByTestId("task-meta-details-embedded")).toBeInTheDocument();
    expect(screen.queryByText("Branch")).not.toBeInTheDocument();
    expect(screen.getByText("Base")).toBeInTheDocument();
  });

  it("does not render Ajax chat controls in embedded task metadata", () => {
    render(<TaskMetaDetails detail={detail({ session_capable: true })} embedded />);
    expect(screen.queryByRole("button", { name: "Ajax chat" })).not.toBeInTheDocument();
  });

  it("shows Test in Dev inside Task details (not on the always-visible page) for ajax-cli tasks", async () => {
    fetchDevDeploy.mockResolvedValue({
      ok: true,
      deploy: {
        phase: "ready_to_deploy",
        phase_label: "Ready to deploy",
        shared_slot: true,
        active: false,
        error: null,
        occupant: null,
      },
    });

    render(
      <TaskMetaDetails detail={detail({ repo: "ajax-cli", qualified_handle: "ajax-cli/demo" })} />,
    );

    await waitFor(() => {
      expect(screen.getByRole("region", { name: "Test in Dev" })).toBeInTheDocument();
    });

    const detailsGroup = screen.getByRole("group");
    expect(
      within(detailsGroup).getByRole("region", { name: "Test in Dev" }),
    ).toBeInTheDocument();
    expect(screen.getAllByRole("region").map((region) => region.getAttribute("aria-label"))).toEqual([
      "Test in Dev",
    ]);
  });
});