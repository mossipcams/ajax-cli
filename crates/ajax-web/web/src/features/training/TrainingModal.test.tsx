import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@/test/testing-library-shim";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import TrainingModal from "./TrainingModal";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";

const statusRoute: { body: unknown; status?: number } = { body: {} };
let postResponse: { body: unknown; status?: number } = { body: {} };
const postCalls: Array<{ url: string; body: Record<string, unknown> }> = [];

vi.stubGlobal(
  "fetch",
  vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    if (method === "POST") {
      postCalls.push({ url, body: JSON.parse(String(init?.body)) });
      return jsonResponse(postResponse.body, postResponse.status);
    }
    if (url.includes("/api/training/status")) {
      return jsonResponse(statusRoute.body, statusRoute.status);
    }
    throw new Error(`unmocked route ${url}`);
  }),
);

function jsonResponse(body: unknown, status?: number): Response {
  return new Response(JSON.stringify(body), {
    status: status ?? 200,
    headers: { "content-type": "application/json" },
  });
}

const idleStatus = {
  ok: true,
  state: "idle",
  runtime_up: false,
  active_profile: null,
  profiles: ["atomic", "swift-1.5"],
  run: null,
  generation: null,
  profile_details: {
    atomic: { label: "Atomic", model: "qwen3-8b", serving: "ctx 122880, 2 slots" },
    "swift-1.5": { label: "Swift 1.5", model: "qwen3-4b", serving: "" },
  },
};

const onOpenChange = vi.fn();
type FetchMock = (i: RequestInfo | URL, o?: RequestInit) => Promise<Response>;

function routeMock(): FetchMock {
  return globalThis.fetch as unknown as FetchMock;
}

function openModal(): void {
  render(<TrainingModal open onOpenChange={onOpenChange} />);
}

function statusCallCount(): number {
  return vi.mocked(globalThis.fetch).mock.calls
    .filter((call) => String(call[0]).includes("/status")).length;
}

async function closedDuringPost(
  settleValue: Response,
  check: (statusCallsBefore: number) => void,
) {
  statusRoute.body = { ...idleStatus, active_profile: "atomic", profiles: ["atomic"] };
  await withDeferredPost(async (settle) => {
    let open = true;
    const noop = vi.fn();
    const view = render(<TrainingModal open={open} onOpenChange={noop} />);
    await screen.findByRole("heading", { name: "llama.cpp & profiles" });
    fireEvent.click(screen.getByRole("button", { name: "Start serving" }));
    fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
    open = false;
    view.rerender(<TrainingModal open={open} onOpenChange={noop} />);
    const countBefore = statusCallCount();
    await act(async () => {
      settle(settleValue);
    });
    check(countBefore);
    open = true;
    view.rerender(<TrainingModal open={open} onOpenChange={noop} />);
    await screen.findByRole("heading", { name: "llama.cpp & profiles" });
  });
}

async function withDeferredPost(
  run: (settle: (response: Response) => void) => Promise<void>,
) {
  const base = routeMock();
  let settlePost: (response: Response) => void = () => undefined;
  const pendingPost = new Promise<Response>((resolve) => {
    settlePost = resolve;
  });
  try {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input, init) => {
        if ((init?.method ?? "GET") !== "POST") return base(input, init);
        return pendingPost;
      }),
    );
    await run(settlePost);
  } finally {
    vi.stubGlobal("fetch", base);
  }
}

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  postCalls.length = 0;
  statusRoute.body = idleStatus;
  statusRoute.status = undefined;
  postResponse = { body: { ok: true } };
});

afterEach(() => {
  vi.runOnlyPendingTimers();
  vi.useRealTimers();
});

describe("TrainingModal", () => {
  it("locks scroll ownership and plays the sheet-rise entrance (#1610)", () => {
    const css = readFileSync(
      join(dirname(fileURLToPath(import.meta.url)), "../../styles/settings.css"),
      "utf8",
    );
    const ruleBody = /(^|\n)\.training-modal\s*\{([^}]*)\}/.exec(css)?.[2] ?? "";
    expect(ruleBody, ".training-modal rule not found in styles/settings.css").not.toBe("");
    expect(ruleBody).toMatch(/overflow-x:\s*hidden/);
    expect(ruleBody).toMatch(/touch-action:\s*pan-y/);
    expect(ruleBody).toMatch(/overscroll-behavior:\s*contain/);
    const ordered = readOrderedStylesSource(join(dirname(fileURLToPath(import.meta.url)), "../.."));
    const bodies = [...ordered.matchAll(/(^|\n)\.training-modal\s*\{([^}]*)\}/g)].map((m) => m[2]);
    expect(
      bodies.some((body) =>
        /animation:\s*sheet-rise\s+var\(--dur-sheet\)\s+var\(--ease-spring\)/.test(body),
      ),
    ).toBe(true);
  });

  it("loads from skeleton to idle Local dialog without a run block", async () => {
    const base = routeMock();
    let settleStatus: (response: Response) => void = () => undefined;
    try {
      vi.stubGlobal(
        "fetch",
        vi.fn(async (input, init) => {
          if (String(input).includes("/status")) {
            return new Promise<Response>((resolve) => {
              settleStatus = resolve;
            });
          }
          return base(input, init);
        }),
      );
      openModal();
      expect(screen.getByTestId("training-loading")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Start serving" })).toBeNull();
      await act(async () => {
        settleStatus(jsonResponse(idleStatus));
        vi.advanceTimersByTime(10);
      });
      expect(await screen.findByRole("heading", { name: "llama.cpp & profiles" })).toBeTruthy();
      expect(screen.queryByTestId("training-loading")).toBeNull();
      expect(screen.getByRole("dialog", { name: "Local" })).toBeTruthy();
      expect(screen.getByRole("heading", { name: "Local", level: 2 })).toBeTruthy();
      expect(screen.queryByRole("heading", { name: "Training", level: 2 })).toBeNull();
      expect(screen.queryByTestId("training-local-run")).toBeNull();
    } finally {
      vi.stubGlobal("fetch", base);
    }
  });

  it("renders serving and active-run summaries without loss or eta noise", async () => {
    statusRoute.body = { ...idleStatus, active_profile: "atomic", runtime_up: true };
    const view = render(<TrainingModal open onOpenChange={onOpenChange} />);
    expect(await screen.findByTestId("llama-state")).toHaveTextContent("Serving · atomic");
    expect(screen.getByText("serving")).toBeTruthy();
    expect(screen.getByText("ctx 122880, 2 slots")).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Stop serving" }).length).toBeGreaterThan(0);
    view.unmount();

    statusRoute.body = {
      ...idleStatus,
      state: "train:lfm-train",
      active_profile: "unsloth",
      run: {
        kind: "lfm-train",
        started: "2026-07-19T08:00:00Z",
        running: true,
        progress: { step: 1240, total: 3000, loss: 1.2345, eta_s: 360 },
        log_tail: ["loss=1.2", "step 1240"],
      },
    };
    openModal();
    const block = await screen.findByTestId("training-local-run");
    expect(screen.getByRole("region", { name: "Training progress" })).toBe(block);
    expect(block).toHaveTextContent("Unsloth train");
    expect(block).toHaveTextContent(/elapsed/);
    expect(block).toHaveTextContent("Step 1240 / 3000");
    expect(block).not.toHaveTextContent("1.23");
    expect(block).not.toHaveTextContent("~6 min");
    const bar = screen.getByRole("progressbar", { name: "Training step progress" });
    expect(bar).toHaveAttribute("max", "3000");
    expect(bar).toHaveAttribute("value", "1240");
    for (const name of ["Stop run", "Unsloth train", "Data generation", "Wake train"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
  });

  it("requires confirm before mutations and honours cancel", async () => {
    statusRoute.body = { ...idleStatus, active_profile: "llama", profiles: ["llama", "unsloth"] };
    openModal();
    fireEvent.click(await screen.findByRole("button", { name: /unsloth/ }));
    expect(postCalls).toHaveLength(0);
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(postCalls).toHaveLength(0);
    expect(screen.queryByTestId("training-confirm")).toBeNull();
    expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
    expect(await screen.findByRole("button", { name: /unsloth/ })).toBeTruthy();

    fireEvent.click(await screen.findByRole("button", { name: /unsloth/ }));
    expect(postCalls).toHaveLength(0);
    const confirm = await screen.findByTestId("training-confirm");
    expect(confirm).toHaveTextContent("Switch the active profile to unsloth?");

    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(postCalls).toHaveLength(1));
    expect(postCalls[0].url).toContain("/api/training/models/switch");
    expect(postCalls[0].body).toEqual({ profile: "unsloth", confirm: true });

    fireEvent.click(screen.getByRole("button", { name: "Start serving" }));
    expect(postCalls).toHaveLength(1);
    expect(await screen.findByTestId("training-confirm"))
      .toHaveTextContent("Start llama.cpp serving for the active profile?");

    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(postCalls).toHaveLength(2));
    expect(postCalls[1].url).toContain("/api/training/serve");
    expect(postCalls[1].body).toEqual({ confirm: true });
  });

  it("disables profile switching while busy or while a serve request is in flight", async () => {
    statusRoute.body = {
      ...idleStatus,
      state: "train:lfm-train",
      active_profile: "llama",
      profiles: ["llama", "unsloth"],
    };
    const view = render(<TrainingModal open onOpenChange={onOpenChange} />);
    expect(await screen.findByRole("button", { name: /unsloth/ })).toBeDisabled();
    expect(
      screen.getByText(/Switching is unavailable while (a job is in progress|state is train:)/),
    ).toBeTruthy();
    view.unmount();

    statusRoute.body = { ...idleStatus, active_profile: "atomic" };
    await withDeferredPost(async (settle) => {
      const view = render(<TrainingModal open onOpenChange={onOpenChange} />);
      fireEvent.click(await screen.findByRole("button", { name: "Start serving" }));
      fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
      expect(await screen.findByRole("button", { name: /Swift 1\.5/ })).toBeDisabled();
      expect(screen.getByRole("button", { name: /Atomic/ })).toBeDisabled();
      expect(screen.queryByText(/Switching is unavailable while/)).toBeNull();
      await act(async () => {
        settle(jsonResponse({ ok: true }));
      });
      view.unmount();
    });
  });

  it("polls status while open and loads profiles from the status route only", async () => {
    vi.mocked(globalThis.fetch).mockClear();
    statusRoute.body = { ...idleStatus, active_profile: "atomic", runtime_up: true };
    let open = true;
    const { rerender } = render(<TrainingModal open={open} onOpenChange={onOpenChange} />);
    await screen.findByRole("heading", { name: "llama.cpp & profiles" });
    const urls = vi.mocked(globalThis.fetch).mock.calls.map((call) => String(call[0]));
    expect(urls.some((url) => url.includes("/api/training/status"))).toBe(true);
    expect(urls.some((url) => url.includes("/api/training/models"))).toBe(false);
    await act(async () => {
      vi.advanceTimersByTime(6000);
    });
    const whileOpen = statusCallCount();
    expect(whileOpen).toBeGreaterThanOrEqual(2);
    open = false;
    rerender(<TrainingModal open={open} onOpenChange={onOpenChange} />);
    await act(async () => {
      vi.advanceTimersByTime(9000);
    });
    expect(statusCallCount()).toBe(whileOpen);
  });

  it("labels the in-flight serve action and survives a double-clicked Confirm", async () => {
    statusRoute.body = { ...idleStatus, active_profile: "atomic" };
    const servePosts = () =>
      vi.mocked(globalThis.fetch).mock.calls.filter(
        ([url, init]) => String(url).includes("/api/training/serve") && init?.method === "POST",
      ).length;

    await withDeferredPost(async (settle) => {
      openModal();
      fireEvent.click(await screen.findByRole("button", { name: "Start serving" }));
      const confirm = await screen.findByRole("button", { name: "Confirm" });
      fireEvent.click(confirm);
      expect(await screen.findByRole("button", { name: /Starting/ })).toHaveAttribute("aria-busy", "true");
      fireEvent.click(confirm);
      expect(servePosts()).toBe(1);
      expect(confirm).toBeDisabled();
      await act(async () => {
        settle(new Response(JSON.stringify({ ok: false, error: "boom" }), {
          status: 500,
          headers: { "content-type": "application/json" },
        }));
      });
      expect(await screen.findByTestId("training-action-error")).toHaveTextContent("boom");
      expect(screen.getByRole("button", { name: "Confirm" })).toBeEnabled();
      expect(servePosts()).toBe(1);
    });
  });

  it("ignores close-during-post failures without stale errors or extra status polls", async () => {
    await closedDuringPost(
      new Response(JSON.stringify({ ok: false, error: "boom" }), {
        status: 500,
        headers: { "content-type": "application/json" },
      }),
      () => {
        expect(screen.queryByTestId("training-action-error")).toBeNull();
      },
    );
    let countBefore = 0;
    await closedDuringPost(jsonResponse({ ok: true }), (before) => {
      countBefore = before;
      expect(statusCallCount()).toBe(countBefore);
    });
    expect(statusCallCount()).toBeGreaterThan(countBefore);
  });

  it("surfaces status, poll, and action errors with recovery paths (#1627)", async () => {
    statusRoute.body = { ok: false, error: "host unreachable" };
    statusRoute.status = 502;
    let view = render(<TrainingModal open onOpenChange={onOpenChange} />);
    expect(await screen.findByTestId("training-status-error")).toHaveTextContent("host unreachable");
    view.unmount();

    statusRoute.body = { ok: false, error: "training host command failed" };
    statusRoute.status = 500;
    view = render(<TrainingModal open onOpenChange={onOpenChange} />);
    expect(await screen.findByTestId("training-status-error")).toHaveTextContent(
      "training host command failed",
    );
    statusRoute.body = idleStatus;
    statusRoute.status = undefined;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("heading", { name: "llama.cpp & profiles" })).toBeTruthy();
    expect(screen.queryByTestId("training-status-error")).toBeNull();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    view.unmount();

    statusRoute.body = idleStatus;
    statusRoute.status = undefined;
    openModal();
    await screen.findByRole("heading", { name: "llama.cpp & profiles" });
    expect(screen.queryByTestId("training-profiles-error")).toBeNull();
    statusRoute.body = { ok: false, error: "training host command failed" };
    statusRoute.status = 502;
    await act(async () => {
      vi.advanceTimersByTime(3000);
    });
    const banner = await screen.findByTestId("training-profiles-error");
    expect(banner.textContent?.startsWith("Model list unavailable:")).toBe(true);
    expect(banner.textContent).toContain("training host command failed");
    expect(banner.textContent).not.toContain("<");
    expect(screen.queryByTestId("training-status-error")).toBeNull();
    statusRoute.body = idleStatus;
    statusRoute.status = undefined;
    await act(async () => {
      vi.advanceTimersByTime(3000);
    });
    await waitFor(() => expect(screen.queryByTestId("training-profiles-error")).toBeNull());

    statusRoute.body = { ...idleStatus, active_profile: "atomic" };
    postResponse = { body: { ok: false, error: "a job is running" }, status: 409 };
    view = render(<TrainingModal open onOpenChange={onOpenChange} />);
    fireEvent.click(await screen.findByRole("button", { name: "Start serving" }));
    expect(
      await screen.findByText("Start llama.cpp serving for the active profile?"),
    ).toBeTruthy();
    fireEvent.click(await screen.findByRole("button", { name: "Confirm" }));
    expect(await screen.findByTestId("training-action-error")).toHaveTextContent("a job is running");
    view.unmount();
  });

  it("plays sheet entrance CSS, exports public.ts only, and exits via sheet-rise (#1610)", async () => {
    const mod = await import("./public");
    expect(Object.keys(mod)).toEqual(["TrainingModal"]);

    let resolveFinished: () => void = () => undefined;
    const finished = new Promise<void>((resolve) => {
      resolveFinished = resolve;
    });
    const animate = vi.fn(() => ({ finished }));
    Object.defineProperty(Element.prototype, "animate", {
      configurable: true,
      writable: true,
      value: animate,
    });
    const onExit = vi.fn();
    try {
      render(<TrainingModal open onOpenChange={onExit} />);
      await screen.findByRole("heading", { name: "llama.cpp & profiles" });
      fireEvent.click(screen.getByRole("button", { name: "Close" }));
      expect(animate).toHaveBeenCalled();
      expect(screen.getByRole("dialog", { name: "Local" })).toBeTruthy();
      expect(onExit).not.toHaveBeenCalled();
      await act(async () => {
        resolveFinished();
      });
      expect(onExit).toHaveBeenCalledTimes(1);
      expect(onExit).toHaveBeenCalledWith(false);
    } finally {
      delete (Element.prototype as { animate?: unknown }).animate;
    }
  });
});