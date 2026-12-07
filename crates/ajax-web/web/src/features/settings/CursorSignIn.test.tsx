import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen, act } from "@testing-library/react";
import * as api from "@/shared/lib/api";
import CursorSignIn from "./CursorSignIn";

const AUTH_URL = "https://cursor.com/sign-in?session=abc123";

async function startSignIn() {
  fireEvent.click(screen.getByTestId("cursor-sign-in"));
  expect(api.startCursorLogin).toHaveBeenCalledOnce();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
}

describe("CursorSignIn", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it.each([
    ["Sign in again", true],
    ["Sign in with Cursor", false],
    ["Sign in with Cursor", undefined],
  ] as const)("labels the button %s when signedIn is %s", async (label, signedIn) => {
    vi.spyOn(api, "fetchCursorLoginPhase").mockResolvedValue({ phase: "idle" });
    render(
      signedIn === undefined ? <CursorSignIn /> : <CursorSignIn signedIn={signedIn} />,
    );
    expect(await screen.findByRole("button", { name: label })).toBeInTheDocument();
  });

  it("polls to the waiting phase and shows the sign-in link with the button disabled", async () => {
    const phaseSpy = vi
      .spyOn(api, "fetchCursorLoginPhase")
      .mockResolvedValueOnce({ phase: "idle" })
      .mockResolvedValue({ phase: "waiting", url: AUTH_URL });
    vi.spyOn(api, "startCursorLogin").mockResolvedValue({ phase: "idle" });

    render(<CursorSignIn />);
    await startSignIn();
    vi.advanceTimersByTime(2000);

    const link = await screen.findByTestId("cursor-sign-in-link");
    expect(link).toHaveAttribute("href", AUTH_URL);
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("rel", "noopener noreferrer");
    expect(phaseSpy).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId("cursor-sign-in")).toBeDisabled();
  });

  it("stops polling after a successful sign-in without re-fetching status", async () => {
    const phaseSpy = vi
      .spyOn(api, "fetchCursorLoginPhase")
      .mockResolvedValueOnce({ phase: "idle" })
      .mockResolvedValueOnce({ phase: "waiting", url: AUTH_URL })
      .mockResolvedValueOnce({ phase: "verifying" })
      .mockResolvedValueOnce({ phase: "succeeded", email: "op@example.com", expiresAtMs: null })
      .mockResolvedValue({ phase: "succeeded", email: "op@example.com", expiresAtMs: null });
    vi.spyOn(api, "startCursorLogin").mockResolvedValue({ phase: "idle" });

    render(<CursorSignIn />);
    await startSignIn();
    await vi.advanceTimersByTimeAsync(2000);
    await vi.advanceTimersByTimeAsync(2000);
    await vi.advanceTimersByTimeAsync(2000);
    await vi.advanceTimersByTimeAsync(0);

    const callsAfterSuccess = phaseSpy.mock.calls.length;
    expect(callsAfterSuccess).toBe(4);

    await vi.advanceTimersByTimeAsync(10000);
    expect(phaseSpy).toHaveBeenCalledTimes(callsAfterSuccess);
  });

  it("notifies the parent after a successful sign-in", async () => {
    vi.spyOn(api, "fetchCursorLoginPhase")
      .mockResolvedValueOnce({ phase: "idle" })
      .mockResolvedValueOnce({ phase: "waiting", url: AUTH_URL })
      .mockResolvedValue({ phase: "succeeded", email: "op@example.com", expiresAtMs: null });
    vi.spyOn(api, "startCursorLogin").mockResolvedValue({ phase: "idle" });
    const onSignedIn = vi.fn();

    render(<CursorSignIn onSignedIn={onSignedIn} />);
    await startSignIn();
    await vi.advanceTimersByTimeAsync(4000);

    expect(onSignedIn).toHaveBeenCalledOnce();
  });

  it("cancels the sign-in and shows the failed message", async () => {
    vi.spyOn(api, "fetchCursorLoginPhase").mockResolvedValue({ phase: "waiting", url: AUTH_URL });
    const startSpy = vi.spyOn(api, "startCursorLogin").mockResolvedValue({
      phase: "waiting",
      url: AUTH_URL,
    });
    const cancelSpy = vi.spyOn(api, "cancelCursorLogin").mockResolvedValue({
      phase: "failed",
      message: "cancelled",
    });

    render(<CursorSignIn />);
    await startSignIn();
    fireEvent.click(await screen.findByTestId("cursor-sign-in-cancel"));

    expect(cancelSpy).toHaveBeenCalledOnce();
    expect(await screen.findByText("Sign-in failed: cancelled")).toBeInTheDocument();
    expect(startSpy).toHaveBeenCalledOnce();
  });

  it("clears polling on unmount", async () => {
    const phaseSpy = vi.spyOn(api, "fetchCursorLoginPhase").mockResolvedValue({
      phase: "waiting",
      url: AUTH_URL,
    });
    vi.spyOn(api, "startCursorLogin").mockResolvedValue({ phase: "waiting", url: AUTH_URL });

    const { unmount } = render(<CursorSignIn />);
    await startSignIn();
    vi.advanceTimersByTime(2000);
    await screen.findByTestId("cursor-sign-in-link");
    const callsBeforeUnmount = phaseSpy.mock.calls.length;

    unmount();
    await vi.advanceTimersByTimeAsync(10000);

    expect(phaseSpy).toHaveBeenCalledTimes(callsBeforeUnmount);
  });

  it.each([
    [
      "starting sign-in fails",
      () => vi.spyOn(api, "startCursorLogin").mockRejectedValue(new Error("network down")),
      "Sign-in failed: could not start sign-in",
    ],
    [
      "start returns failed",
      () =>
        vi.spyOn(api, "startCursorLogin").mockResolvedValue({
          phase: "failed",
          message: "node missing",
        }),
      "Sign-in failed: node missing",
    ],
  ])("re-enables the button and stops polling when %s", async (_label, mockStart, message) => {
    const phaseSpy = vi.spyOn(api, "fetchCursorLoginPhase").mockResolvedValue({ phase: "idle" });
    mockStart();

    render(<CursorSignIn />);
    fireEvent.click(screen.getByTestId("cursor-sign-in"));
    expect(await screen.findByText(message)).toBeInTheDocument();
    expect(screen.getByTestId("cursor-sign-in")).toBeEnabled();

    const callsAfterFailure = phaseSpy.mock.calls.length;
    await vi.advanceTimersByTimeAsync(6000);
    expect(phaseSpy).toHaveBeenCalledTimes(callsAfterFailure);
  });

  it("refuses to render a non-https sign-in link", async () => {
    vi.spyOn(api, "fetchCursorLoginPhase").mockResolvedValue({ phase: "idle" });
    vi.spyOn(api, "startCursorLogin").mockResolvedValue({
      phase: "waiting",
      url: "javascript:alert(1)",
    });

    render(<CursorSignIn />);
    fireEvent.click(screen.getByTestId("cursor-sign-in"));
    expect(await screen.findByText("Sign-in failed: unexpected sign-in link")).toBeInTheDocument();
    expect(screen.queryByTestId("cursor-sign-in-link")).not.toBeInTheDocument();
  });
});