import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WebAction } from "@/shared/lib/types";
import { ApiError } from "@/shared/lib/types";
import { IncompatibleResponseError } from "@/shared/lib/contracts";
import { DROP_UNDO_MS } from "@/shared/lib/polling";
import {
  armDropUndo,
  commitConfirmedAction,
  runTaskAction,
  type DropUndoHandles,
} from "./taskMutations";

const dropAction = { action: "drop" } as WebAction;
const loadingDetail = { ok: true, response: {} };

function freshHandles(): DropUndoHandles {
  return { dropTimerRef: { current: null } };
}

function dropCtx() {
  return {
    executeOperation: vi.fn().mockResolvedValue(loadingDetail),
    callbacks: { onResult: vi.fn(), onDismiss: vi.fn() },
    handles: freshHandles(),
  };
}

function dropCtxWithUndo() {
  const results: Array<{ onUndo?: () => void }> = [];
  const callbacks = {
    onResult: vi.fn((_message: unknown, _output: unknown, _isError: unknown, options: unknown) => {
      results.push((options ?? {}) as { onUndo?: () => void });
    }),
    onDismiss: vi.fn(),
  };
  return { ...dropCtx(), callbacks, results };
}

async function armTwoDrops(
  executeOperation: ReturnType<typeof vi.fn>,
  callbacks: ReturnType<typeof dropCtx>["callbacks"],
  handles: DropUndoHandles,
  gapMs = 1000,
) {
  armDropUndo(dropAction, "web/first", null, callbacks, handles, executeOperation);
  await vi.advanceTimersByTimeAsync(gapMs);
  armDropUndo(dropAction, "web/second", null, callbacks, handles, executeOperation);
}

describe("armDropUndo", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("posts both drops when a second drop is armed inside the first undo window", async () => {
    const { executeOperation, callbacks, handles } = dropCtx();
    await armTwoDrops(executeOperation, callbacks, handles);
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS);
    expect(executeOperation).toHaveBeenCalledTimes(2);
    expect(executeOperation).toHaveBeenNthCalledWith(
      1,
      expect.objectContaining({ task_handle: "web/first", action: "drop", confirmed: true }),
    );
    expect(executeOperation).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({ task_handle: "web/second", action: "drop", confirmed: true }),
    );
  });

  it("keeps the second drop's undo window independent of the first", async () => {
    const { executeOperation, callbacks, handles } = dropCtx();
    await armTwoDrops(executeOperation, callbacks, handles);
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS - 1000);
    expect(executeOperation).toHaveBeenCalledTimes(1);
    expect(executeOperation).toHaveBeenLastCalledWith(
      expect.objectContaining({ task_handle: "web/first" }),
    );
    await vi.advanceTimersByTimeAsync(1000);
    expect(executeOperation).toHaveBeenCalledTimes(2);
    expect(executeOperation).toHaveBeenLastCalledWith(
      expect.objectContaining({ task_handle: "web/second" }),
    );
  });

  it("undoing the second drop does not cancel the first", async () => {
    const { executeOperation, callbacks, handles, results } = dropCtxWithUndo();
    await armTwoDrops(executeOperation, callbacks, handles);
    results[1]?.onUndo?.();
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS);
    expect(executeOperation).toHaveBeenCalledTimes(1);
    expect(executeOperation).toHaveBeenCalledWith(
      expect.objectContaining({ task_handle: "web/first" }),
    );
  });

  it.each([
    [
      "visibilitychange",
      () => {
        Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
        document.dispatchEvent(new Event("visibilitychange"));
      },
      () => {
        Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
      },
    ],
    ["pagehide", () => window.dispatchEvent(new Event("pagehide")), () => {}],
  ] as const)("commits immediately on %s during the undo window", async (_event, trigger, cleanup) => {
    const { executeOperation, callbacks, handles } = dropCtx();
    armDropUndo(dropAction, "web/x", null, callbacks, handles, executeOperation);
    trigger();
    await vi.advanceTimersByTimeAsync(0);
    expect(executeOperation).toHaveBeenCalledOnce();
    expect(executeOperation).toHaveBeenCalledWith(
      expect.objectContaining({ task_handle: "web/x", action: "drop", confirmed: true }),
    );
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS);
    expect(executeOperation).toHaveBeenCalledOnce();
    cleanup();
  });

  it("does not commit a second time when the timer fires after a hide commit", async () => {
    const { executeOperation, callbacks, handles } = dropCtx();
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    armDropUndo(dropAction, "web/x", null, callbacks, handles, executeOperation);
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new Event("pagehide"));
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS * 2);
    expect(executeOperation).toHaveBeenCalledOnce();
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
  });

  it("ignores hide events after Undo settles the drop", async () => {
    const { executeOperation, callbacks, handles, results } = dropCtxWithUndo();
    armDropUndo(dropAction, "web/x", null, callbacks, handles, executeOperation);
    results[0]?.onUndo?.();
    window.dispatchEvent(new Event("pagehide"));
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS);
    expect(executeOperation).not.toHaveBeenCalled();
  });
});

describe("commitConfirmedAction", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("defers merge-pr through the undo window before posting", async () => {
    const executeOperation = vi.fn().mockResolvedValue(loadingDetail);
    const onResult = vi.fn();
    commitConfirmedAction(
      { action: "merge-pr", label: "Merge PR" } as WebAction,
      "web/x",
      "tap-1",
      { onResult, onMutated: vi.fn() },
      freshHandles(),
      executeOperation,
    );
    expect(executeOperation).not.toHaveBeenCalled();
    expect(onResult).toHaveBeenCalledWith(
      "Merge PR for web/x…",
      null,
      false,
      expect.objectContaining({ onUndo: expect.any(Function) }),
    );
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS - 1);
    expect(executeOperation).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(executeOperation).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ task_handle: "web/x", action: "merge-pr", confirmed: true }),
    );
  });

  it("defers create-pr through the undo window before posting", async () => {
    const executeOperation = vi.fn().mockResolvedValue(loadingDetail);
    const onResult = vi.fn();
    commitConfirmedAction(
      { action: "create-pr", label: "Create PR" } as WebAction,
      "web/x",
      "tap-1",
      { onResult, onMutated: vi.fn() },
      freshHandles(),
      executeOperation,
    );
    expect(executeOperation).not.toHaveBeenCalled();
    expect(onResult).toHaveBeenCalledWith(
      "Create PR for web/x…",
      null,
      false,
      expect.objectContaining({ onUndo: expect.any(Function) }),
    );
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS);
    expect(executeOperation).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ task_handle: "web/x", action: "create-pr", confirmed: true }),
    );
  });

  it("cancels the merge-pr post when Undo is pressed", async () => {
    const executeOperation = vi.fn().mockResolvedValue(loadingDetail);
    const { callbacks, results } = dropCtxWithUndo();
    const mergeAction = { action: "merge-pr", label: "Merge PR" } as WebAction;
    commitConfirmedAction(
      mergeAction,
      "web/x",
      "tap-1",
      { ...callbacks, onMutated: vi.fn() },
      freshHandles(),
      executeOperation,
    );
    results[0]?.onUndo?.();
    await vi.advanceTimersByTimeAsync(DROP_UNDO_MS);
    expect(executeOperation).not.toHaveBeenCalled();
  });
});

describe("runTaskAction", () => {
  const fixCiAction = { action: "fix-ci", label: "Fix CI" } as WebAction;

  it("reports the server's own message when executeOperation rejects with a non-network error", async () => {
    const executeOperation = vi.fn().mockRejectedValue(
      new IncompatibleResponseError("operation.ok is not a boolean"),
    );
    const onResult = vi.fn();
    await runTaskAction(fixCiAction, "web/x", true, null, { onResult, onMutated: vi.fn() }, executeOperation);
    expect(onResult).toHaveBeenLastCalledWith(
      expect.stringContaining("Incompatible server response"),
      null,
      true,
    );
    expect(onResult.mock.calls.at(-1)?.[0]).not.toContain("network");
  });

  it("reports a network error label when executeOperation rejects with a network ApiError", async () => {
    const executeOperation = vi.fn().mockRejectedValue(new ApiError("network", "Failed to fetch"));
    const onResult = vi.fn();
    await runTaskAction(fixCiAction, "web/x", true, null, { onResult, onMutated: vi.fn() }, executeOperation);
    expect(onResult).toHaveBeenLastCalledWith(
      expect.stringContaining("Action failed — network error"),
      null,
      true,
    );
  });

  it("does not report progress or output for other actions", async () => {
    const executeOperation = vi.fn().mockResolvedValue({
      ok: true,
      response: { ok: true, output: "done" },
    });
    const onResult = vi.fn();
    const onMutated = vi.fn();
    await runTaskAction(fixCiAction, "web/x", true, null, { onResult, onMutated }, executeOperation);
    expect(onResult).not.toHaveBeenCalled();
    expect(onMutated).toHaveBeenCalledOnce();
  });
});