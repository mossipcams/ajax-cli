import { describe, it, expect, afterEach, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import cockpitFixture from "@/fixtures/cockpit.json";
import type { BrowserCockpitView } from "@/shared/lib/types";
import { ApiError } from "@/shared/lib/api";
import { gestureBusyGate } from "@/shared/lib/cockpitPoll";
import { useCockpitResource } from "./useCockpitResource";

const chaos = process.env.AJAX_CHAOS === "1";
const cockpit = cockpitFixture as BrowserCockpitView;
const fetchCockpit = vi.fn<() => Promise<BrowserCockpitView>>();
const http503 = new ApiError("http", "HTTP 503", 503);

vi.mock("@/shared/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/shared/lib/api")>();
  return { ...actual, fetchCockpit: () => fetchCockpit() };
});

function view(title: string, handle: string, status: string): BrowserCockpitView {
  return { cards: [{ qualified_handle: handle, title, status, actions: [] } as never] } as BrowserCockpitView;
}

describe("useCockpitResource", () => {
  beforeEach(() => {
    fetchCockpit.mockReset();
    Object.defineProperty(document, "hidden", { configurable: true, value: false });
  });
  afterEach(() => {
    vi.clearAllMocks();
    while (gestureBusyGate.isBusy()) gestureBusyGate.end();
  });

  it("starts in loading with checking connection and fetches while hidden", async () => {
    const { result } = renderHook(() => useCockpitResource());
    expect(result.current.cockpit).toEqual({ status: "loading", data: null, error: null });
    expect(result.current.connection).toBe("checking");
    expect(result.current.connectionDetail).toBeNull();
    Object.defineProperty(document, "hidden", { configurable: true, value: true });
    fetchCockpit.mockResolvedValue(cockpit);
    await act(async () => { await result.current.loadCockpit(); });
    expect(fetchCockpit).toHaveBeenCalledTimes(1);
    expect(result.current.cockpit.status).toBe("ready");
    expect(result.current.connection).toBe("connected");
  });

  it.each([
    ["collapses concurrent loadCockpit calls with the in-flight guard", undefined, 1],
    ["schedules one trailing fetch when loadCockpit is called with trailing while in flight", { trailing: true }, 2],
  ])("%s", async (_label, opts, callsAfter) => {
    let resolve!: (value: BrowserCockpitView) => void;
    const pending = new Promise<BrowserCockpitView>((res) => { resolve = res; });
    if (callsAfter === 2) fetchCockpit.mockReturnValueOnce(pending).mockResolvedValueOnce(cockpit);
    else fetchCockpit.mockReturnValue(pending);
    const { result } = renderHook(() => useCockpitResource());
    let first!: Promise<void>;
    let second!: Promise<void>;
    await act(async () => {
      first = result.current.loadCockpit();
      second = result.current.loadCockpit(opts);
    });
    expect(fetchCockpit).toHaveBeenCalledTimes(1);
    await act(async () => { resolve(cockpit); await first; await second; });
    await vi.waitFor(() => expect(fetchCockpit).toHaveBeenCalledTimes(callsAfter));
    expect(result.current.cockpit.status).toBe("ready");
  });

  it("maps a successful poll to ready and suppresses unchanged projection", async () => {
    fetchCockpit.mockResolvedValue(cockpit);
    const { result } = renderHook(() => useCockpitResource());
    await act(async () => { await result.current.loadCockpit(); });
    expect(result.current.cockpit).toEqual({ status: "ready", data: cockpit, error: null });
    expect(result.current.connection).toBe("connected");
    expect(result.current.connectionDetail).toBeNull();
    const readyCockpit = result.current.cockpit;
    await act(async () => { await result.current.loadCockpit(); });
    expect(result.current.cockpit).toBe(readyCockpit);
    expect(result.current.connection).toBe("connected");
  });

  it("maps first poll failure with no data to error", async () => {
    fetchCockpit.mockRejectedValue(http503);
    const { result } = renderHook(() => useCockpitResource());
    await act(async () => { await result.current.loadCockpit(); });
    expect(result.current.cockpit).toEqual({
      status: "error",
      data: null,
      error: expect.objectContaining({ kind: "http", message: "HTTP 503" }),
    });
    expect(result.current.connection).toBe("disconnected");
  });

  it.each([
    [new ApiError("network", "Failed to fetch"), "backend unreachable" as const],
    [new ApiError("stale-session", "HTTP 401", 401), "stale session" as const],
    [new ApiError("http", "HTTP 500", 500), "disconnected" as const],
  ])("maps ApiError kinds to connection states", async (error, connection) => {
    fetchCockpit.mockRejectedValueOnce(error);
    const { result } = renderHook(() => useCockpitResource());
    await act(async () => { await result.current.loadCockpit(); });
    expect(result.current.connection).toBe(connection);
    expect(result.current.connectionDetail).toBe(error.message);
  });

  it("maps non-ApiError throws to backend unreachable with message", async () => {
    fetchCockpit.mockRejectedValue(new Error("offline"));
    const { result } = renderHook(() => useCockpitResource());
    await act(async () => { await result.current.loadCockpit(); });
    expect(result.current.connection).toBe("backend unreachable");
    expect(result.current.connectionDetail).toBe("offline");
    expect(result.current.cockpit.status).toBe("error");
  });

  it("maps stale poll failure, recovers via applyCockpit, and tracks connection errors", async () => {
    fetchCockpit.mockResolvedValueOnce(cockpit).mockRejectedValueOnce(http503);
    const { result } = renderHook(() => useCockpitResource());
    await act(async () => { await result.current.loadCockpit(); await result.current.loadCockpit(); });
    expect(result.current.cockpit.status).toBe("stale");
    expect(result.current.cockpit.data).toEqual(cockpit);
    expect(result.current.cockpit.error).toMatchObject({ kind: "http", message: "HTTP 503" });
    expect(result.current.connection).toBe("disconnected");
    expect(result.current.connectionDetail).toBe("HTTP 503");
    act(() => { result.current.applyCockpit(structuredClone(cockpit)); });
    expect(result.current.cockpit.status).toBe("ready");
    expect(result.current.cockpit.data).toEqual(cockpit);
    expect(result.current.connection).toBe("connected");
    const readyCockpit = result.current.cockpit;
    act(() => { result.current.applyConnectionError(new ApiError("http", "HTTP 500", 500)); });
    expect(result.current.cockpit).toBe(readyCockpit);
    expect(result.current.connection).toBe("disconnected");
    expect(result.current.connectionDetail).toBe("HTTP 500");
    act(() => { result.current.applyCockpit(cockpit); });
    expect(result.current.cockpit).toEqual({ status: "ready", data: cockpit, error: null });
    expect(result.current.connection).toBe("connected");
    expect(result.current.connectionDetail).toBeNull();
  });

  it("gesture-busy loadCockpit defers interval poll but not trailing resume applyCockpit", async () => {
    fetchCockpit.mockResolvedValue(cockpit);
    const { result } = renderHook(() => useCockpitResource());
    gestureBusyGate.begin();
    await act(async () => { await result.current.loadCockpit({ deferDuringGesture: true }); });
    expect(result.current.cockpit.status).toBe("loading");
    expect(fetchCockpit).toHaveBeenCalledTimes(1);
    act(() => { gestureBusyGate.end(); });
    expect(result.current.cockpit.status).toBe("ready");
    expect(result.current.cockpit.data).toEqual(cockpit);
    gestureBusyGate.begin();
    await act(async () => { await result.current.loadCockpit({ trailing: true }); });
    expect(result.current.cockpit.status).toBe("ready");
    const changed = structuredClone(cockpit);
    changed.cards[0] = { ...changed.cards[0], title: "Mutation title" };
    act(() => { result.current.applyCockpit(changed); });
    expect(result.current.cockpit.data?.cards[0].title).toBe("Mutation title");
  });

  it("keeps loadCockpit, applyCockpit, and applyConnectionError referentially stable", () => {
    const { result, rerender } = renderHook(() => useCockpitResource());
    const firstLoad = result.current.loadCockpit;
    const firstApply = result.current.applyCockpit;
    const firstError = result.current.applyConnectionError;
    rerender();
    rerender();
    expect(result.current.loadCockpit).toBe(firstLoad);
    expect(result.current.applyCockpit).toBe(firstApply);
    expect(result.current.applyConnectionError).toBe(firstError);
  });
});

describe.runIf(chaos)("gestureBusy SEVERE cockpit truth", () => {
  const fresh = view("FRESH", "ajax-cli/fresh", "running");
  const stale = view("STALE", "ajax-cli/stale", "idle");
  beforeEach(() => {
    while (gestureBusyGate.isBusy()) gestureBusyGate.end();
    fetchCockpit.mockReset();
  });
  afterEach(() => {
    while (gestureBusyGate.isBusy()) gestureBusyGate.end();
    vi.clearAllMocks();
  });
  it("HIGH: deferred poll after mutation must not clobber fresher cockpit when gesture ends", async () => {
    let resolveFetch!: (value: BrowserCockpitView) => void;
    fetchCockpit.mockImplementation(() => new Promise((resolve) => { resolveFetch = resolve; }));
    const { result } = renderHook(() => useCockpitResource());
    gestureBusyGate.begin();
    let loadDone!: Promise<void>;
    await act(async () => { loadDone = result.current.loadCockpit({ deferDuringGesture: true }); });
    await act(async () => { result.current.applyCockpit(fresh); });
    await waitFor(() => expect(result.current.cockpit.data?.cards[0]?.title).toBe("FRESH"));
    await act(async () => { resolveFetch(stale); await loadDone; });
    expect(result.current.cockpit.data?.cards[0]?.title).toBe("FRESH");
    await act(async () => { gestureBusyGate.end(); await new Promise((r) => setTimeout(r, 0)); });
    expect(result.current.cockpit.data?.cards[0]?.title).toBe("FRESH");
  });
  it("HIGH: leaked gestureBusy begin without end must not freeze cockpit updates forever", async () => {
    fetchCockpit.mockResolvedValue(fresh);
    const { result } = renderHook(() => useCockpitResource());
    gestureBusyGate.begin();
    await act(async () => { await result.current.loadCockpit({ deferDuringGesture: true }); });
    await act(async () => { result.current.applyCockpit(fresh); });
    expect(result.current.cockpit.data?.cards[0]?.title).toBe("FRESH");
    fetchCockpit.mockResolvedValue(stale);
    await act(async () => { await result.current.loadCockpit({ deferDuringGesture: true }); });
    expect(result.current.cockpit.data?.cards[0]?.title).toBe("FRESH");
    expect(gestureBusyGate.isBusy()).toBe(true);
  });
});