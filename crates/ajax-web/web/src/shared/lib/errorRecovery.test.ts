import { describe, it, expect } from "vitest";
import { ApiError } from "./api";
import { operatorErrorPresentation } from "./errorRecovery";

describe("operatorErrorPresentation", () => {
  it.each([
    [
      { message: "Run this in tmux", code: "needs_terminal" },
      "open_terminal",
      "needs_terminal",
      "Run this in tmux — open the terminal",
    ],
    [
      { message: "browser session required", code: "stale_session" },
      "reload_session",
      "stale_session",
      "browser session required — reload the page",
    ],
    [
      { message: "missing", code: "task_not_found" },
      "none",
      "task_not_found",
      "missing",
    ],
    [
      { kind: "network", message: "offline" },
      "retry",
      "network",
      "Action failed — network error",
    ],
  ] as const)("maps coded input %#", (input, hint, telemetryKind, message) => {
    const result = operatorErrorPresentation(input);
    expect(result.hint).toBe(hint);
    expect(result.telemetryKind).toBe(telemetryKind);
    expect(result.message).toBe(message);
  });

  it("maps confirmation_required without changing the message", () => {
    const result = operatorErrorPresentation({
      message: "confirm first",
      code: "confirmation_required",
    });
    expect(result.hint).toBe("retry");
    expect(result.telemetryKind).toBe("confirmation_required");
  });

  it("does not duplicate terminal suffix when message already mentions terminal", () => {
    const result = operatorErrorPresentation({
      message: "Open the terminal to continue",
      code: "needs_terminal",
    });
    expect(result.message).toBe("Open the terminal to continue");
  });

  it("falls back to stale-session kind", () => {
    const result = operatorErrorPresentation(
      new ApiError("stale-session", "Session expired", 401),
    );
    expect(result.telemetryKind).toBe("stale_session");
    expect(result.hint).toBe("reload_session");
  });

  it.each([
    [{ message: "busy", code: "conflict" }, "conflict"],
    [new ApiError("conflict", "busy", 409), "conflict"],
    [{ message: "nope", code: "unsupported_action" }, "operation_failed"],
    [{ message: "nope", code: "unknown_action" }, "operation_failed"],
  ] as const)("conflict and failure kinds %#", (input, kind) => {
    expect(operatorErrorPresentation(input).telemetryKind).toBe(kind);
  });

  it("maps command_failed and missing code to operation_failed with default message", () => {
    const coded = operatorErrorPresentation({ message: "", code: "command_failed" });
    expect(coded.message).toBe("Action failed");
    expect(coded.telemetryKind).toBe("operation_failed");

    const missing = operatorErrorPresentation({ message: "server said no" });
    expect(missing.message).toBe("server said no");
    expect(missing.telemetryKind).toBe("operation_failed");
  });

  it("maps auth-proxy ApiError to sign-in expired without reload suffix", () => {
    const result = operatorErrorPresentation(new ApiError("auth-proxy", "Sign-in expired", 401));
    expect(result.message).toBe("Sign-in expired. Sign in, then try again.");
    expect(result.hint).toBe("none");
    expect(result.telemetryKind).toBe("stale_session");
  });

  it("reads ApiError code when present", () => {
    const error = new ApiError("conflict", "already running", 409, null, "conflict");
    expect(operatorErrorPresentation(error).telemetryKind).toBe("conflict");
  });
});