import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { render, screen, fireEvent, act, waitFor } from "@testing-library/react";
import DiffReview from "./DiffReview";
import diffReviewSource from "./DiffReview?raw";
import * as api from "@/shared/lib/api";
import type { DiffFileView, DiffJudgmentView, TaskDiffView } from "@/shared/lib/types";
import { SWIPE_PAGE_COMMIT_MS } from "@/shared/hooks/useSwipePageTransition";
import { setSwipeEnterDirection } from "@/shared/lib/swipeEnter";

vi.mock("@/shared/lib/swipeEnter", async () => {
  const actual = await vi.importActual<typeof import("@/shared/lib/swipeEnter")>(
    "@/shared/lib/swipeEnter",
  );
  return {
    ...actual,
    setSwipeEnterDirection: vi.fn(actual.setSwipeEnterDirection),
  };
});

vi.mock("@/shared/lib/api", async () => {
  const actual = await vi.importActual<typeof import("@/shared/lib/api")>("@/shared/lib/api");
  return {
    ...actual,
    fetchTaskPullRequests: vi.fn(),
    fetchTaskDiff: vi.fn(),
  };
});

afterEach(() => {
  vi.restoreAllMocks();
});

function judgmentFor(files: DiffFileView[], flags: DiffJudgmentView["flags"] = []): DiffJudgmentView {
  const signal = files.filter((file) => file.role === "signal");
  const noise = files.filter((file) => file.role === "noise");
  const reading_order = [...signal]
    .sort((left, right) => {
      const churn =
        right.additions + right.deletions - (left.additions + left.deletions);
      if (churn !== 0) return churn;
      return left.path.localeCompare(right.path);
    })
    .map((file) => file.path);
  return {
    totals: {
      files: files.length,
      signal: signal.length,
      noise: noise.length,
      additions: files.reduce((sum, file) => sum + file.additions, 0),
      deletions: files.reduce((sum, file) => sum + file.deletions, 0),
    },
    reading_order,
    flags,
  };
}

function diffView(
  partial: Omit<TaskDiffView, "judgment"> & { judgment?: DiffJudgmentView },
): TaskDiffView {
  return {
    ...partial,
    judgment: partial.judgment ?? judgmentFor(partial.files),
  };
}

const defaultFiles: DiffFileView[] = [
  {
    path: "src/a.ts",
    status: "modified",
    role: "signal",
    additions: 2,
    deletions: 1,
    hunks: [
      {
        header: "@@ -1,2 +1,3 @@",
        lines: [" context", "-old", "+new", "+more"],
      },
    ],
  },
];

async function mountDiffReview(props: Parameters<typeof DiffReview>[0] = { handle: "web/fix-login" }) {
  render(<DiffReview {...props} />);
  return screen.findByTestId("diff-review");
}

beforeEach(() => {
  vi.mocked(setSwipeEnterDirection).mockClear();
  vi.mocked(api.fetchTaskPullRequests).mockResolvedValue([
    {
      number: 12,
      title: "Retry",
      url: "https://example.com/12",
      state: "OPEN",
      head_ref: "ajax/fix-login",
      head_sha: "abc",
    },
    {
      number: 9,
      title: "First",
      url: "https://example.com/9",
      state: "MERGED",
      head_ref: "ajax/fix-login",
      head_sha: "def",
    },
  ]);
  vi.mocked(api.fetchTaskDiff).mockResolvedValue(
    diffView({
      source: "pr:12",
      pr: {
        number: 12,
        title: "Retry",
        url: "https://example.com/12",
        state: "OPEN",
        head_ref: "ajax/fix-login",
        head_sha: "abc",
      },
      files: defaultFiles,
      judgment: judgmentFor(defaultFiles, [
        {
          kind: "dependency_manifest",
          severity: "info",
          path: "src/a.ts",
        },
      ]),
    }),
  );
});

describe("DiffReview", () => {
  it("renders the diff review without harness swap and with PR judgment chrome", async () => {
    expect(diffReviewSource).not.toMatch(/HarnessSwap/);
    expect(diffReviewSource).not.toMatch(/onSwappedAgent/);
    expect(diffReviewSource).not.toMatch(/\bagent\?:/);

    render(<DiffReview handle="web/fix-login" title="Fix login" />);
    expect(await screen.findByTestId("diff-pr-strip")).toBeInTheDocument();
    expect(screen.queryByTestId("harness-swap")).not.toBeInTheDocument();
    expect(screen.getByTestId("diff-pr-12")).toHaveTextContent("#12 OPEN");
    expect(screen.getByTestId("diff-pr-9")).toHaveTextContent("#9 MERGED");
    expect(screen.getByTestId("diff-source")).toHaveTextContent("pr:12");
    expect(screen.getByTestId("diff-open-github")).toHaveAttribute(
      "href",
      "https://example.com/12",
    );
    expect(api.fetchTaskDiff).toHaveBeenCalledWith("web/fix-login", { pr: 12 });
    expect(await screen.findByTestId("diff-orientation")).toHaveTextContent(
      "1 files · 1 signal · 0 noise · +2 −1",
    );
    expect(screen.getByTestId("diff-flags")).toBeInTheDocument();
    expect(screen.getByTestId("diff-flag")).toHaveAttribute(
      "data-flag-kind",
      "dependency_manifest",
    );
    expect(screen.getByTestId("diff-flag")).toHaveTextContent(
      "dependency manifest changed",
    );
    expect(screen.getByTestId("diff-flag")).not.toHaveTextContent("dependency_manifest");
    expect(screen.getByTestId("diff-guide-strip")).toBeInTheDocument();
    expect(screen.getByTestId("diff-guide-chip")).toHaveTextContent("a.ts");
    expect(await screen.findByTestId("diff-hunk-viewer")).toBeInTheDocument();
    expect(screen.getByTestId("diff-hunk")).toHaveTextContent("+new");
    fireEvent.click(screen.getByText("← Files"));
    fireEvent.click(screen.getByTestId("diff-flag"));
    expect(await screen.findByTestId("diff-hunk-viewer")).toBeInTheDocument();
  });

  it("shows empty local chip when no PRs exist", async () => {
    vi.mocked(api.fetchTaskPullRequests).mockResolvedValue([]);
    vi.mocked(api.fetchTaskDiff).mockResolvedValue(
      diffView({ source: "local", pr: null, files: [] }),
    );
    render(<DiffReview handle="web/fix-login" />);
    expect(await screen.findByTestId("diff-pr-local")).toBeInTheDocument();
    expect(screen.getByTestId("diff-empty")).toHaveTextContent("No file changes");
    expect(screen.getByTestId("diff-orientation")).toHaveTextContent(
      "0 files · 0 signal · 0 noise · +0 −0",
    );
  });

  it("still loads a local diff when PR list fetch fails", async () => {
    vi.mocked(api.fetchTaskPullRequests).mockRejectedValue(new api.ApiError("http", "gh down", 502));
    vi.mocked(api.fetchTaskDiff).mockResolvedValue(
      diffView({ source: "local", pr: null, files: [] }),
    );
    render(<DiffReview handle="web/fix-login" />);
    expect(await screen.findByTestId("diff-pr-local")).toBeInTheDocument();
    expect(screen.getByTestId("diff-pr-list-error")).toHaveTextContent(
      "Could not load pull requests — gh down",
    );
    expect(screen.getByTestId("diff-empty")).toHaveTextContent("No file changes");
    expect(api.fetchTaskDiff).toHaveBeenCalledWith("web/fix-login", { local: true });
  });

  it("surfaces load errors", async () => {
    vi.mocked(api.fetchTaskPullRequests).mockRejectedValue(new api.ApiError("http", "gh down", 502));
    vi.mocked(api.fetchTaskDiff).mockRejectedValue(new api.ApiError("http", "git failed", 502));
    render(<DiffReview handle="web/fix-login" />);
    expect(await screen.findByTestId("diff-error")).toHaveTextContent("git failed");
  });

  it("shows loading-diff copy after pull requests resolve", async () => {
    let resolvePrs!: (value: Awaited<ReturnType<typeof api.fetchTaskPullRequests>>) => void;
    let resolveDiff!: (value: TaskDiffView) => void;
    vi.mocked(api.fetchTaskPullRequests).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvePrs = resolve;
        }),
    );
    vi.mocked(api.fetchTaskDiff).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveDiff = resolve;
        }),
    );

    render(<DiffReview handle="web/fix-login" />);
    expect(await screen.findByTestId("diff-loading")).toHaveTextContent(
      "Loading pull requests…",
    );

    await act(async () => {
      resolvePrs([]);
    });
    expect(await screen.findByTestId("diff-loading")).toHaveTextContent("Loading diff…");

    await act(async () => {
      resolveDiff(diffView({ source: "local", pr: null, files: [] }));
    });
    expect(await screen.findByTestId("diff-pr-local")).toBeInTheDocument();
  });

  it("ignores stale diff responses when selectedPr changes quickly", async () => {
    const prDiff = (number: number, path: string, line: string) =>
      diffView({
        source: `pr:${number}`,
        pr: {
          number,
          title: number === 9 ? "First" : "Retry",
          url: `https://example.com/${number}`,
          state: number === 9 ? "MERGED" : "OPEN",
          head_ref: "ajax/fix-login",
          head_sha: number === 9 ? "def" : "abc",
        },
        files: [{
          path,
          status: "modified",
          role: "signal",
          additions: 1,
          deletions: 0,
          hunks: [{ header: "@@", lines: [line] }],
        }],
      });
    const pr9Diff = prDiff(9, "src/fresh.ts", "+fresh");
    const pr12Diff = prDiff(12, "src/stale.ts", "+stale");

    const resolvers: Array<(value: TaskDiffView) => void> = [];
    vi.mocked(api.fetchTaskDiff).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvers.push(resolve);
        }),
    );

    const { rerender } = render(<DiffReview handle="web/fix-login" selectedPr={12} />);
    await waitFor(() => expect(resolvers).toHaveLength(1));

    rerender(<DiffReview handle="web/fix-login" selectedPr={9} />);
    await waitFor(() => expect(resolvers).toHaveLength(2));

    await act(async () => {
      resolvers[1](pr9Diff);
    });
    expect(await screen.findByTestId("diff-source")).toHaveTextContent("pr:9");
    expect(screen.getByTestId("diff-file")).toHaveTextContent("src/fresh.ts");

    await act(async () => {
      resolvers[0](pr12Diff);
    });
    expect(screen.getByTestId("diff-source")).toHaveTextContent("pr:9");
    expect(screen.getByTestId("diff-file")).toHaveTextContent("src/fresh.ts");
  });

  it("shows a fallback banner when PR patch fell back to local diff", async () => {
    vi.mocked(api.fetchTaskDiff).mockResolvedValue(
      diffView({
        source: "local",
        pr: null,
        fell_back_from_pr: 12,
        files: [
          {
            path: "src/a.ts",
            status: "modified",
            role: "signal",
            additions: 1,
            deletions: 0,
            hunks: [{ header: "@@", lines: ["+new"] }],
          },
        ],
      }),
    );

    render(<DiffReview handle="web/fix-login" selectedPr={12} />);

    const banner = await screen.findByTestId("diff-fallback-banner");
    expect(banner).toHaveTextContent("PR #12 patch unavailable");
    expect(banner).toHaveTextContent("local");
    expect(screen.getByTestId("diff-source")).toHaveTextContent("local");
  });

  it("notifies parent when a PR chip is selected", async () => {
    const onSelectPr = vi.fn();
    render(<DiffReview handle="web/fix-login" onSelectPr={onSelectPr} />);
    fireEvent.click(await screen.findByTestId("diff-pr-9"));
    expect(onSelectPr).toHaveBeenCalledWith(9);
  });

  it.each([
    {
      label: "does not swipe-back when the gesture starts on a hunk",
      target: "hunk" as const,
      startX: 40,
      endX: 140,
    },
    {
      label: "does not swipe-back on a left swipe",
      target: "root" as const,
      startX: 200,
      endX: 120,
    },
  ])("$label", async ({ target, startX, endX }) => {
    const onBack = vi.fn();
    render(<DiffReview handle="web/fix-login" onBack={onBack} />);
    const node =
      target === "hunk"
        ? await screen.findByTestId("diff-hunk")
        : await screen.findByTestId("diff-review");
    fireEvent.touchStart(node, { changedTouches: [{ clientX: startX, clientY: 80 }] });
    fireEvent.touchMove(node, { changedTouches: [{ clientX: endX, clientY: 80 }] });
    fireEvent.touchEnd(node, { changedTouches: [{ clientX: endX, clientY: 82 }] });
    expect(onBack).not.toHaveBeenCalled();
  });

  it("swipe-backs on a right swipe", async () => {
    const onBack = vi.fn();
    const root = await mountDiffReview({ handle: "web/fix-login", onBack });
    vi.useFakeTimers();
    try {
      Object.defineProperty(root, "clientWidth", { value: 390, configurable: true });
      fireEvent.touchStart(root, { changedTouches: [{ clientX: 40, clientY: 80 }] });
      fireEvent.touchMove(root, { changedTouches: [{ clientX: 140, clientY: 82 }] });
      fireEvent.touchEnd(root, { changedTouches: [{ clientX: 140, clientY: 82 }] });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
      });
      expect(onBack).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });

  it("backs via the button after the commit animation", async () => {
    const onBack = vi.fn();
    await mountDiffReview({ handle: "web/fix-login", onBack });
    await screen.findByTestId("diff-hunk");
    vi.useFakeTimers();
    try {
      fireEvent.click(screen.getByText("← Back"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
      });
      expect(onBack).toHaveBeenCalledOnce();
      expect(setSwipeEnterDirection).toHaveBeenCalledWith("right");
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not double-navigate when Back is clicked during settle", async () => {
    const onBack = vi.fn();
    const root = await mountDiffReview({ handle: "web/fix-login", onBack });
    await screen.findByTestId("diff-hunk");
    vi.useFakeTimers();
    try {
      Object.defineProperty(root, "clientWidth", { value: 390, configurable: true });
      fireEvent.click(screen.getByText("← Back"));
      fireEvent.click(screen.getByText("← Back"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(SWIPE_PAGE_COMMIT_MS + 50);
      });
      expect(onBack).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });

  it("lists signal files first, collapses noise, and opens top signal by churn", async () => {
    const files: DiffFileView[] = [
      {
        path: "Cargo.lock",
        status: "modified",
        role: "noise",
        additions: 100,
        deletions: 50,
        hunks: [{ header: "@@", lines: ["+lock"] }],
      },
      {
        path: "src/b.ts",
        status: "modified",
        role: "signal",
        additions: 1,
        deletions: 0,
        hunks: [{ header: "@@", lines: ["+b"] }],
      },
      {
        path: "src/a.ts",
        status: "modified",
        role: "signal",
        additions: 5,
        deletions: 2,
        hunks: [{ header: "@@", lines: ["+a"] }],
      },
    ];
    vi.mocked(api.fetchTaskDiff).mockResolvedValue(diffView({ source: "local", pr: null, files }));
    render(<DiffReview handle="web/fix-login" />);
    expect(await screen.findByTestId("diff-hunk-viewer")).toBeInTheDocument();
    expect(screen.getByTestId("diff-file")).toHaveTextContent("src/a.ts");
    fireEvent.click(screen.getByText("← Files"));
    const rows = screen.getAllByTestId("diff-file-row");
    expect(rows[0]).toHaveTextContent("src/a.ts");
    expect(rows[1]).toHaveTextContent("src/b.ts");
    expect(screen.queryByText("Cargo.lock")).not.toBeInTheDocument();
    expect(screen.getByTestId("diff-noise-toggle")).toHaveTextContent("1 noise");
    fireEvent.click(screen.getByTestId("diff-noise-toggle"));
    expect(screen.getByText("Cargo.lock")).toBeInTheDocument();
  });

  it("stays on collapsed file list when only noise files exist", async () => {
    vi.mocked(api.fetchTaskDiff).mockResolvedValue(
      diffView({
        source: "local",
        pr: null,
        files: [{
          path: "Cargo.lock",
          status: "modified",
          role: "noise",
          additions: 2,
          deletions: 1,
          hunks: [{ header: "@@", lines: ["+lock"] }],
        }],
      }),
    );
    render(<DiffReview handle="web/fix-login" />);
    expect(await screen.findByTestId("diff-file-list")).toBeInTheDocument();
    expect(screen.queryByTestId("diff-hunk-viewer")).not.toBeInTheDocument();
    expect(screen.getByTestId("diff-noise-toggle")).toHaveTextContent("1 noise");
    expect(screen.queryByTestId("diff-file-row")).not.toBeInTheDocument();
    expect(screen.queryByTestId("diff-guide-strip")).not.toBeInTheDocument();
  });
});