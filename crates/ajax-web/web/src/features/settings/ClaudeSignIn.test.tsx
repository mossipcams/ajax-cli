import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, fireEvent, screen, act } from "@testing-library/react";
import * as api from "@/shared/lib/api";
import ClaudeSignIn from "./ClaudeSignIn";

const AUTH_URL = "https://claude.ai/sign-in?session=abc123";

function idle(targets: ("sandbox" | "host")[]) {
  return { phase: "idle" as const, targets };
}

function waiting(targets: ("sandbox" | "host")[] = ["sandbox", "host"], url = AUTH_URL) {
  return { phase: "waiting" as const, target: "sandbox" as const, url, targets };
}

async function flush() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
}

describe("ClaudeSignIn", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("renders one target without the note", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(idle(["host"]));
    render(<ClaudeSignIn />);
    expect(await screen.findByTestId("claude-sign-in-host")).toHaveTextContent("Sign in to Claude");
    expect(screen.queryByText(/Tasks in the sandbox/)).not.toBeInTheDocument();
  });

  it("renders two targets with the note", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(idle(["sandbox", "host"]));
    render(<ClaudeSignIn />);
    expect(await screen.findByTestId("claude-sign-in-sandbox")).toHaveTextContent("Sign in to Claude (sandbox)");
    expect(screen.getByTestId("claude-sign-in-host")).toHaveTextContent("Sign in to Claude (host)");
    expect(screen.getByText("Tasks in the sandbox use the sandbox login. Tasks with the sandbox off use the host login.")).toBeInTheDocument();
  });

  it("start sends the right target", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(idle(["sandbox", "host"]));
    const startSpy = vi.spyOn(api, "startClaudeLogin").mockResolvedValue({
      phase: "starting",
      target: "host",
      targets: ["sandbox", "host"],
    });
    render(<ClaudeSignIn />);
    fireEvent.click(await screen.findByTestId("claude-sign-in-host"));
    await flush();
    expect(startSpy).toHaveBeenCalledExactlyOnceWith("host");
    expect(await screen.findByText("Starting Claude sign-in…")).toBeInTheDocument();
  });

  it("waiting shows the link and form", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting());
    render(<ClaudeSignIn />);
    const link = await screen.findByTestId("claude-sign-in-link");
    expect(link).toHaveAttribute("href", AUTH_URL);
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("rel", "noopener noreferrer");
    expect(screen.getByText("Approve the sign-in, copy the code Claude shows, then paste it here.")).toBeInTheDocument();
    expect(screen.getByLabelText("Sign-in code")).toBe(screen.getByTestId("claude-sign-in-code"));
    const input = screen.getByTestId("claude-sign-in-code");
    expect(input).toHaveAttribute("type", "text");
    expect(input).toHaveAttribute("autocomplete", "off");
    expect(input).toHaveAttribute("autocapitalize", "none");
    expect(input).toHaveAttribute("autocorrect", "off");
    expect(input).toHaveAttribute("spellcheck", "false");
    expect(input).toHaveAttribute("enterkeyhint", "done");
    expect(screen.getByRole("button", { name: "Finish sign-in" })).toBeDisabled();
    expect(screen.getByTestId("claude-sign-in-sandbox")).toBeDisabled();
  });

  it("submit trims, sends once and clears the field", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting());
    const submitSpy = vi.spyOn(api, "submitClaudeLoginCode").mockResolvedValue({
      phase: "verifying",
      target: "sandbox",
      targets: ["sandbox", "host"],
    });
    render(<ClaudeSignIn />);
    const input = await screen.findByTestId("claude-sign-in-code");
    fireEvent.change(input, { target: { value: "  abc123  " } });
    fireEvent.click(screen.getByRole("button", { name: "Finish sign-in" }));
    await flush();
    expect(submitSpy).toHaveBeenCalledExactlyOnceWith("abc123");
    expect(input).toHaveValue("");
    expect(await screen.findByText("Checking the code…")).toBeInTheDocument();
  });

  it.each([
    ["409", "code expired"],
    ["400", "invalid code"],
  ])("rejected code (%s) shows the message and keeps the form usable", async (_status, message) => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting());
    vi.spyOn(api, "submitClaudeLoginCode").mockRejectedValue(new Error(message));
    render(<ClaudeSignIn />);
    const input = await screen.findByTestId("claude-sign-in-code");
    fireEvent.change(input, { target: { value: "bad-code" } });
    fireEvent.click(screen.getByRole("button", { name: "Finish sign-in" }));
    await flush();
    expect(await screen.findByTestId("claude-sign-in-error")).toHaveTextContent(`Sign-in failed: ${message}`);
    expect(input).toHaveValue("");
    fireEvent.change(input, { target: { value: "next-code" } });
    expect(screen.getByRole("button", { name: "Finish sign-in" })).toBeEnabled();
  });

  it("success via submit calls onSignedIn exactly once and stops polling", async () => {
    const fetchSpy = vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting());
    vi.spyOn(api, "submitClaudeLoginCode").mockResolvedValue({
      phase: "succeeded",
      target: "sandbox",
      targets: ["sandbox", "host"],
    });
    const onSignedIn = vi.fn();
    render(<ClaudeSignIn onSignedIn={onSignedIn} />);
    const input = await screen.findByTestId("claude-sign-in-code");
    fireEvent.change(input, { target: { value: "abc123" } });
    fireEvent.click(screen.getByRole("button", { name: "Finish sign-in" }));
    await flush();
    expect(await screen.findByText("Signed in to Claude (sandbox).")).toBeInTheDocument();
    expect(onSignedIn).toHaveBeenCalledOnce();
    const callsAfterSuccess = fetchSpy.mock.calls.length;
    await vi.advanceTimersByTimeAsync(10000);
    expect(fetchSpy).toHaveBeenCalledTimes(callsAfterSuccess);
    expect(onSignedIn).toHaveBeenCalledOnce();
  });

  it("success via polling calls onSignedIn exactly once and stops polling", async () => {
    const fetchSpy = vi
      .spyOn(api, "fetchClaudeLogin")
      .mockResolvedValueOnce(waiting())
      .mockResolvedValue({ phase: "succeeded", target: "sandbox", targets: ["sandbox", "host"] });
    const onSignedIn = vi.fn();
    render(<ClaudeSignIn onSignedIn={onSignedIn} />);
    await screen.findByTestId("claude-sign-in-link");
    await vi.advanceTimersByTimeAsync(2000);
    expect(await screen.findByText("Signed in to Claude (sandbox).")).toBeInTheDocument();
    expect(onSignedIn).toHaveBeenCalledOnce();
    const callsAfterSuccess = fetchSpy.mock.calls.length;
    await vi.advanceTimersByTimeAsync(10000);
    expect(fetchSpy).toHaveBeenCalledTimes(callsAfterSuccess);
    expect(onSignedIn).toHaveBeenCalledOnce();
  });

  it("succeeded with one target says Signed in to Claude.", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue({
      phase: "succeeded",
      target: "host",
      targets: ["host"],
    });
    render(<ClaudeSignIn />);
    expect(await screen.findByText("Signed in to Claude.")).toBeInTheDocument();
  });

  it("resumes a waiting flow on mount", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting());
    const startSpy = vi.spyOn(api, "startClaudeLogin");
    render(<ClaudeSignIn />);
    expect(await screen.findByTestId("claude-sign-in-link")).toHaveAttribute("href", AUTH_URL);
    expect(await screen.findByTestId("claude-sign-in-code")).toBeInTheDocument();
    expect(startSpy).not.toHaveBeenCalled();
  });

  it("does not call onSignedIn for a succeeded state on mount", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue({
      phase: "succeeded",
      target: "host",
      targets: ["sandbox", "host"],
    });
    const onSignedIn = vi.fn();
    render(<ClaudeSignIn onSignedIn={onSignedIn} />);
    expect(await screen.findByText("Signed in to Claude (host).")).toBeInTheDocument();
    await flush();
    expect(onSignedIn).not.toHaveBeenCalled();
  });

  it("cancel returns to idle and stops polling", async () => {
    const fetchSpy = vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting());
    const cancelSpy = vi.spyOn(api, "cancelClaudeLogin").mockResolvedValue(idle(["sandbox", "host"]));
    render(<ClaudeSignIn />);
    fireEvent.click(await screen.findByTestId("claude-sign-in-cancel"));
    await flush();
    expect(cancelSpy).toHaveBeenCalledOnce();
    expect(screen.queryByTestId("claude-sign-in-link")).not.toBeInTheDocument();
    expect(screen.getByTestId("claude-sign-in-sandbox")).toBeEnabled();
    const callsAfterCancel = fetchSpy.mock.calls.length;
    await vi.advanceTimersByTimeAsync(10000);
    expect(fetchSpy).toHaveBeenCalledTimes(callsAfterCancel);
  });

  it("never renders an unexpected link as an anchor", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockResolvedValue(waiting(["sandbox", "host"], "https://example.com/sign-in"));
    render(<ClaudeSignIn />);
    expect(await screen.findByText("Sign-in failed: unexpected sign-in link")).toBeInTheDocument();
    expect(screen.queryByTestId("claude-sign-in-link")).not.toBeInTheDocument();
    expect(screen.getByTestId("claude-sign-in-cancel")).toBeInTheDocument();
  });

  it("renders nothing when the first fetch fails", async () => {
    vi.spyOn(api, "fetchClaudeLogin").mockRejectedValue(new Error("network down"));
    const { container } = render(<ClaudeSignIn />);
    await flush();
    expect(container).toBeEmptyDOMElement();
  });
});
