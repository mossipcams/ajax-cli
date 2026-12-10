import { describe, it, expect, vi, afterEach } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import * as api from "@/shared/lib/api";
import AgentSignIn from "./AgentSignIn";

type Harness = api.AgentAuthStatus;

function harness(
  name: Harness["harness"],
  overrides: Partial<Omit<Harness, "harness">> = {},
): Harness {
  return {
    harness: name,
    installed: true,
    signedIn: null,
    detail: null,
    version: null,
    ...overrides,
  };
}

function mockAgents(harnesses: Harness[]) {
  return vi.spyOn(api, "fetchAgentAuthStatus").mockResolvedValue({ harnesses });
}

function mockCursor() {
  vi.spyOn(api, "fetchCursorLoginPhase").mockResolvedValue({ phase: "idle" });
}

function renderAgents(harnesses: Harness[]) {
  mockCursor();
  mockAgents(harnesses);
  render(<AgentSignIn />);
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("AgentSignIn", () => {
  it("renders harness rows in server order inside one status list", async () => {
    renderAgents([
      harness("claude", { signedIn: true }),
      harness("codex", { signedIn: false, detail: "Run `codex login` on the host" }),
      harness("cursor", { detail: "Could not determine sign-in status" }),
      harness("pi", { installed: false, detail: "pi is not installed on the host" }),
    ]);

    const section = await screen.findByTestId("agent-signin-settings");
    expect(within(section).getByRole("heading", { name: "Agents" })).toBeInTheDocument();

    const list = within(section).getByTestId("agent-signin-list");
    expect(within(list).getByTestId("agent-signin-claude")).toBeInTheDocument();
    expect(within(list).getByTestId("agent-signin-codex")).toBeInTheDocument();
    expect(within(list).getAllByRole("term").map((term) => term.textContent)).toEqual([
      "Claude",
      "Codex",
      "Cursor",
      "Pi",
    ]);
    expect(within(list).getAllByRole("term")).toHaveLength(4);
  });

  it("maps signedIn and installed to the four state labels", async () => {
    renderAgents([
      harness("claude", { signedIn: true }),
      harness("codex", { signedIn: false }),
      harness("cursor", {}),
      harness("pi", { installed: false, signedIn: false }),
    ]);

    expect(await screen.findByText("Signed in")).toBeInTheDocument();
    expect(screen.getByText("Signed out")).toBeInTheDocument();
    expect(screen.getByText("Unknown")).toBeInTheDocument();
    expect(screen.getByText("Not installed")).toBeInTheDocument();
  });

  it("keeps the detail in the state cell of its own row", async () => {
    renderAgents([
      harness("claude", {
        signedIn: false,
        detail: "Run `claude auth login` on the host",
      }),
      harness("codex", { signedIn: true }),
      harness("cursor", { signedIn: true }),
      harness("pi", { signedIn: true }),
    ]);

    const claudeRow = await screen.findByTestId("agent-signin-claude");
    const cell = within(claudeRow).getByRole("definition");
    expect(cell).toHaveTextContent("Signed out");
    expect(cell).toHaveTextContent("Run `claude auth login` on the host");
    expect(within(screen.getByTestId("agent-signin-codex")).getByRole("definition")).not.toHaveTextContent("Run");
  });

  it("shows the loading state with the Cursor sign-in button", () => {
    mockCursor();
    vi.spyOn(api, "fetchAgentAuthStatus").mockReturnValue(new Promise(() => {}));

    render(<AgentSignIn />);

    expect(screen.getByText("Checking sign-in…")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with Cursor" })).toBeInTheDocument();
  });

  it("shows an error with the Cursor sign-in button when the status check fails", async () => {
    mockCursor();
    vi.spyOn(api, "fetchAgentAuthStatus").mockRejectedValue(new Error("boom"));

    render(<AgentSignIn />);

    expect(await screen.findByText("Could not check sign-in.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with Cursor" })).toBeInTheDocument();
  });

  it("renders the Cursor sign-in controls once, outside the status list", async () => {
    renderAgents([
      harness("claude", { signedIn: true }),
      harness("codex", { signedIn: true }),
      harness("cursor", { signedIn: false }),
      harness("pi", { signedIn: true }),
    ]);

    const button = await screen.findByTestId("cursor-sign-in");
    expect(button).toHaveTextContent("Sign in with Cursor");
    expect(screen.getAllByTestId("cursor-sign-in")).toHaveLength(1);
    expect(within(screen.getByTestId("agent-signin-list")).queryByTestId("cursor-sign-in")).not.toBeInTheDocument();
  });

  it("shows the harness version when present and omits it when null", async () => {
    renderAgents([
      harness("claude", { signedIn: true, version: "2.1.3" }),
      harness("codex", { signedIn: true }),
    ]);

    const claudeRow = await screen.findByTestId("agent-signin-claude");
    expect(within(claudeRow).getByRole("definition")).toHaveTextContent("Signed in · 2.1.3");
    expect(within(screen.getByTestId("agent-signin-codex")).getByRole("definition")).toHaveTextContent("Signed in");
    expect(within(screen.getByTestId("agent-signin-codex")).getByRole("definition")).not.toHaveTextContent("·");
  });

  it("refetches the report after Cursor sign-in completes", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    mockCursor();
    const agentSpy = mockAgents([
      harness("claude", { signedIn: true }),
      harness("codex", { signedIn: true }),
      harness("cursor", { signedIn: false }),
      harness("pi", { signedIn: true }),
    ]);
    vi.spyOn(api, "fetchCursorLoginPhase")
      .mockResolvedValueOnce({ phase: "idle" })
      .mockResolvedValue({ phase: "succeeded", email: "op@example.com", expiresAtMs: null });
    vi.spyOn(api, "startCursorLogin").mockResolvedValue({ phase: "idle" });

    render(<AgentSignIn />);

    fireEvent.click(await screen.findByTestId("cursor-sign-in"));
    await vi.waitFor(() => expect(agentSpy).toHaveBeenCalledTimes(2), { timeout: 5000 });
  });
});