import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { fireEvent, screen, act, within, render } from "@testing-library/react";
import { StrictMode } from "react";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import * as autoGrowModule from "@/features/chat/composer/autoGrow";
import ChatComposer from "@/features/chat/composer/ChatComposer";
import { ComposerProvider } from "@/features/chat/composer/useComposer";
import * as useChatSpeechModule from "@/features/chat/composer/speech/useChatSpeech";
import * as useSpeechInputModule from "@/shared/hooks/useSpeechInput";
import type { SpeechInputAdapter } from "@/shared/hooks/useSpeechInput";
import { claimSessionViewportOwnership } from "@/shared/lib/sessionViewport";
import { initViewport, isKeyboardOpen } from "@/shared/lib/viewport";
import { chatH, flushRaf, mountChat, prepareChatSurface, send, typeComposer, transport, ChatWithSheet } from "../ChatSurface.testHarness";

const composerCss = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../../styles/chat/composer.css"), "utf8");
const snap = (extra: Record<string, unknown> = {}) => act(() => chatH.snapshot?.({ type: "snapshot", protocolVersion: 2, cursor: 0, model: "auto", turnState: "idle", reset: false, ...extra }));
const imageCaps = () => snap({ promptCapabilities: { image: true, embeddedContext: false } });
const slashSnapshot = (commands = [{ name: "help", description: "Show help" }]) => snap({ availableCommands: commands });
const stageQueued = (next = "Next") => { typeComposer("First"); transport.sendPrompt.mockClear(); typeComposer(next); };
const msg = () => screen.getByLabelText("Message");
const queued = () => screen.getByTestId("session-queued");

const providerBase = {
  handle: "web/fix-login",
  conversation: [] as const,
  conversationRevision: 0,
  composerRef: { current: null },
  scrollToLatest: vi.fn(),
  withdrawQueuedPrompt: vi.fn(),
  sendCancel: vi.fn(),
  markStopped: vi.fn(),
};

function renderGate(opts: Partial<Parameters<typeof ComposerProvider>[0]> & { transcriptError?: string } = {}) {
  const { transcriptError, ...props } = opts;
  return render(
    <ComposerProvider sendPrompt={vi.fn()} sendClear={vi.fn()} connected promptingEnabled={false} busy={false} everOpened agentStarting={false} {...providerBase} {...props}>
      <ChatComposer {...(transcriptError ? { transcriptError } : {})} />
    </ComposerProvider>,
  );
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  sessionStorage.clear();
  document.documentElement.removeAttribute("data-session-viewport");
});

describe("ChatComposer", () => {
  beforeEach(prepareChatSurface);

  it("sends composer messages through ACP on Enter", () => {
    mountChat();
    fireEvent.change(msg(), { target: { value: "Please fix the flaky test" } });
    fireEvent.keyDown(msg(), { key: "Enter", shiftKey: false });
    expect(transport.sendPrompt).toHaveBeenCalledWith("Please fix the flaky test", [], undefined);
    expect(screen.getByTestId("session-message-user")).toHaveTextContent("Please fix the flaky test");
    send({ type: "message", role: "user", text: "Please fix the flaky test", itemId: "u1" });
    expect(screen.getAllByTestId("session-message-user")).toHaveLength(1);
  });

  it("ignores Enter while an IME composition is in progress (#1631)", () => {
    mountChat();
    const input = msg();
    fireEvent.change(input, { target: { value: "にほん" } });
    fireEvent.keyDown(input, { key: "Enter", keyCode: 229, isComposing: true });
    expect(transport.sendPrompt).not.toHaveBeenCalled();
    expect(input).toHaveValue("にほん");
    fireEvent.keyDown(input, { key: "Enter", shiftKey: false });
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("にほん", [], undefined);
  });

  it("queues one editable follow-up and stages it on the host while a turn is live", () => {
    mountChat();
    expect(screen.getByRole("button", { name: "Send" })).toBeInTheDocument();
    typeComposer("First");
    expect(screen.getByRole("button", { name: "Queue" })).toBeInTheDocument();
    transport.sendPrompt.mockClear();
    typeComposer("Next");
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("Next", [], undefined);
    expect(transport.sendCancel).not.toHaveBeenCalled();
    expect(queued()).toHaveTextContent("Queued");
    expect(queued()).toHaveTextContent("Next");
    expect(queued()).toHaveTextContent("Press Enter again to stop and send now");
    expect(screen.getByRole("button", { name: "Stop & send" })).toBeInTheDocument();
  });

  it("does not resend a staged follow-up when the turn ends normally", () => {
    mountChat();
    stageQueued();
    send({ type: "message", role: "user", text: "Next", itemId: "u:cmid-1" });
    send({ type: "turn_end", stopReason: "end_turn" });
    expect(transport.sendPrompt).toHaveBeenCalledTimes(1);
    expect(transport.sendCancel).not.toHaveBeenCalled();
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("session-message-user").at(-1)).toHaveTextContent("Next");
  });

  it("stages attachment-bearing follow-ups on the host while busy", async () => {
    mountChat();
    imageCaps();
    typeComposer("First");
    transport.sendPrompt.mockClear();
    const file = new File(["hello"], "photo.jpg", { type: "image/jpeg" });
    fireEvent.paste(msg(), { clipboardData: { items: [{ kind: "file", type: "image/jpeg", getAsFile: () => file }] } });
    expect(await screen.findByText("photo.jpg")).toBeInTheDocument();
    typeComposer("Next");
    send({ type: "turn_end", stopReason: "end_turn" });
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("Next", expect.arrayContaining([expect.objectContaining({ type: "image", mimeType: "image/jpeg" })]), undefined);
  });

  it("suppresses native paste when the clipboard carries a file", async () => {
    mountChat();
    imageCaps();
    const file = new File(["hello"], "photo.jpg", { type: "image/jpeg" });
    expect(fireEvent.paste(msg(), { clipboardData: { items: [{ kind: "string", type: "text/plain", getAsFile: () => null }, { kind: "file", type: "image/jpeg", getAsFile: () => file }] } })).toBe(false);
    expect(await screen.findByText("photo.jpg")).toBeInTheDocument();
  });

  it("leaves a text-only paste to the browser", () => {
    mountChat();
    imageCaps();
    expect(fireEvent.paste(msg(), { clipboardData: { items: [{ kind: "string", type: "text/plain", getAsFile: () => null }] } })).toBe(true);
  });

  it("stops the turn on a second Enter without resending the staged follow-up", () => {
    mountChat();
    stageQueued();
    fireEvent.keyDown(msg(), { key: "Enter", shiftKey: false });
    expect(transport.sendCancel).toHaveBeenCalledWith(true);
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("Next", [], undefined);
    expect(queued()).toHaveTextContent("Stopping…");
    send({ type: "turn_end", stopReason: "cancelled" });
    expect(transport.sendPrompt).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("session-note-info")).toHaveTextContent("Stopped");
  });

  it("calls sendCancel exactly once on empty submit while queued under StrictMode", () => {
    render(<StrictMode><ChatWithSheet /></StrictMode>);
    stageQueued();
    transport.sendCancel.mockClear();
    fireEvent.keyDown(msg(), { key: "Enter", shiftKey: false });
    expect(transport.sendCancel).toHaveBeenCalledTimes(1);
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("Next", [], undefined);
    expect(queued()).toHaveTextContent("Stopping…");
  });

  it("replaces a queued follow-up when the operator types again (#1081)", () => {
    mountChat();
    typeComposer("First");
    transport.sendPrompt.mockClear();
    transport.sendCancel.mockClear();
    typeComposer("A");
    expect(queued()).toHaveTextContent("A");
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("A", [], undefined);
    transport.sendPrompt.mockClear();
    typeComposer("B");
    expect(transport.sendPrompt).toHaveBeenCalledExactlyOnceWith("B", [], "cmid-1");
    expect(queued()).toHaveTextContent("B");
    expect(msg()).toHaveValue("");
  });

  it("withdraws the host row when the operator edits a staged follow-up", () => {
    mountChat();
    stageQueued();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledWith("cmid-1");
    expect(msg()).toHaveValue("Next");
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
  });

  it("withdraws the host row when the operator removes a staged follow-up", () => {
    mountChat();
    stageQueued();
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledWith("cmid-1");
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
    send({ type: "turn_end", stopReason: "end_turn" });
    expect(transport.sendPrompt).toHaveBeenCalledTimes(1);
    expect(transport.sendPrompt).toHaveBeenCalledWith("Next", [], undefined);
  });

  it("says Enter replaces the queued follow-up while a new draft is typed (#1629)", () => {
    mountChat();
    stageQueued();
    fireEvent.change(msg(), { target: { value: "Newer" } });
    expect(screen.getByRole("button", { name: "Replace queued" })).toBeInTheDocument();
    expect(queued()).toHaveTextContent("Enter replaces this queued message");
    fireEvent.change(msg(), { target: { value: "" } });
    expect(screen.getByRole("button", { name: "Stop & send" })).toBeInTheDocument();
    expect(queued()).toHaveTextContent("Press Enter again to stop and send now");
  });

  it.each([
    { state: "listening" as const, ariaLabel: "Stop voice input", armed: true, disabled: false },
    { state: "connecting" as const, ariaLabel: "Start voice input", armed: false, disabled: true },
  ])("shows warn text while $state", ({ state, ariaLabel, armed, disabled }) => {
    vi.spyOn(useChatSpeechModule, "useChatSpeech").mockReturnValue({
      speechModel: { state, sessionId: "speech-session-test", errorMessage: null, finalTranscript: "", partialTranscript: "", pauseDeadlineMs: undefined, pauseTimerToken: undefined },
      pauseCountdownSeconds: undefined,
      micAriaLabel: ariaLabel,
      micArmed: armed,
      toggleMic: vi.fn(),
      cancelSpeechInput: vi.fn(),
      cancelSpeechTransport: vi.fn(),
    });
    mountChat();
    const mic = screen.getByRole("button", { name: ariaLabel });
    expect(mic.classList.contains("is-armed")).toBe(armed);
    expect(mic.classList.contains("is-connecting")).toBe(state === "connecting");
    expect(mic).toHaveProperty("disabled", disabled);
    expect(mic).toHaveTextContent("Mic");
  });

  it("passes slash commands through session/prompt unchanged", () => {
    mountChat();
    fireEvent.change(msg(), { target: { value: "/web query" } });
    fireEvent.keyDown(msg(), { key: "Enter", shiftKey: false });
    expect(transport.sendPrompt).toHaveBeenCalledWith("/web query", [], undefined);
  });

  it("sends /clear through the clear wire command instead of session/prompt", () => {
    mountChat();
    fireEvent.change(msg(), { target: { value: "/clear" } });
    fireEvent.keyDown(msg(), { key: "Enter", shiftKey: false });
    expect(transport.sendClear).toHaveBeenCalledOnce();
    expect(transport.sendPrompt).not.toHaveBeenCalled();
    expect(screen.queryByTestId("session-message-user")).not.toBeInTheDocument();
  });

  it("offers /clear in slash completion without advertised commands", () => {
    mountChat();
    fireEvent.change(msg(), { target: { value: "/cl" } });
    expect(screen.getByTestId("session-composer-slash-menu")).toBeInTheDocument();
    expect(screen.getByRole("option", { name: /\/clear/ })).toBeInTheDocument();
  });

  it("shows advertised slash matches and inserts on Tab without submitting", () => {
    mountChat();
    slashSnapshot([{ name: "web", description: "Query the web", inputHint: "query" }, { name: "help", description: "Show help" }]);
    const input = msg();
    fireEvent.change(input, { target: { value: "/w" } });
    transport.sendPrompt.mockClear();
    fireEvent.keyDown(input, { key: "Tab" });
    expect(transport.sendPrompt).not.toHaveBeenCalled();
    expect(input).toHaveValue("/web ");
  });

  it.each([
    { name: "click", fire: (el: HTMLElement) => fireEvent.click(el) },
    { name: "pointerdown", fire: (el: HTMLElement) => fireEvent.pointerDown(el, { pointerType: "touch" }) },
  ])("lets operators $name a slash command row on touch devices", ({ fire }) => {
    mountChat();
    slashSnapshot();
    const input = msg();
    fireEvent.change(input, { target: { value: "/" } });
    transport.sendPrompt.mockClear();
    fire(screen.getByRole("option", { name: /\/help/ }));
    expect(input).toHaveValue("/help");
    expect(screen.queryByTestId("session-composer-slash-menu")).not.toBeInTheDocument();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(transport.sendPrompt).toHaveBeenCalledOnce();
  });

  it("keeps the slash menu open on an exact name and closes it when the slash is deleted", () => {
    mountChat();
    slashSnapshot();
    fireEvent.change(msg(), { target: { value: "/help" } });
    expect(screen.getByTestId("session-composer-slash-menu")).toBeInTheDocument();
    fireEvent.change(msg(), { target: { value: "help" } });
    expect(screen.queryByTestId("session-composer-slash-menu")).not.toBeInTheDocument();
  });

  it("places attach, model, mic, and send on the hotbar with icon-only controls", () => {
    mountChat();
    imageCaps();
    const composer = screen.getByTestId("session-composer");
    const hotbar = screen.getByTestId("session-composer-hotbar");
    const textarea = msg();
    expect(composer).toContainElement(hotbar);
    expect(hotbar).not.toContainElement(textarea);
    const scope = within(hotbar);
    for (const name of ["Attach", /voice input/i, "Send"] as const) expect(scope.getByRole("button", { name })).toBeInTheDocument();
    expect(scope.getByRole("button", { name: "Attach" })).toHaveTextContent("");
    expect(scope.getByRole("button", { name: "Send" })).toHaveTextContent("");
    expect(hotbar.compareDocumentPosition(textarea) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("clears stale keyboard band geometry after composer blur when visualViewport stays shrunken", () => {
    const vvListeners: Record<string, Array<() => void>> = {};
    let vvHeight = 800;
    vi.stubGlobal("innerHeight", 800);
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 1; });
    vi.stubGlobal("visualViewport", {
      get height() { return vvHeight; },
      get offsetTop() { return 0; },
      addEventListener: (t: string, h: () => void) => { (vvListeners[t] ??= []).push(h); },
      removeEventListener: vi.fn(),
    });
    window.scrollTo = vi.fn();
    claimSessionViewportOwnership();
    const dispose = initViewport();
    mountChat();
    const textarea = msg();
    act(() => textarea.focus());
    vvHeight = 500;
    for (const handler of vvListeners.resize ?? []) handler();
    expect(isKeyboardOpen()).toBe(true);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("500px");
    act(() => { textarea.blur(); document.dispatchEvent(new FocusEvent("focusout", { bubbles: true })); });
    expect(isKeyboardOpen()).toBe(false);
    expect(document.documentElement.style.getPropertyValue("--app-height")).toBe("");
    expect(screen.getByTestId("session-chat-surface").style.paddingBottom).toBe("");
    dispose();
  });

  it("hugs the bottom edge with no safe-area pad on composer or textarea (#1034)", () => {
    const strip = (css: string) => css.replace(/\/\*[\s\S]*?\*\//g, "");
    const bodies = [".session-composer", ".session-composer textarea", "html.keyboard-open .session-composer textarea"].map((sel) => strip(composerCss.match(new RegExp(`${sel.replace(".", "\\.")}\\s*\\{([^}]*)\\}`))?.[1] ?? ""));
    for (const body of bodies) expect(body).not.toMatch(/env\(safe-area-inset-bottom\)/);
    const actions = strip(composerCss.match(/\.session-composer-actions\s*\{([^}]*)\}/)?.[1] ?? "");
    const sendBtn = strip(composerCss.match(/\.session-composer-send\s*\{([^}]*)\}/)?.[1] ?? "");
    expect(actions).toMatch(/margin-left:\s*auto/);
    expect(sendBtn).not.toMatch(/margin-left:\s*auto/);
  });

  it("restores unsent composer text after leaving and returning to the task", () => {
    const { unmount } = mountChat({ handle: "web/fix-login" });
    fireEvent.change(msg(), { target: { value: "draft before navigate" } });
    unmount();
    mountChat({ handle: "web/fix-login" });
    expect(msg()).toHaveValue("draft before navigate");
  });

  it("auto-grows the textarea when restoring a stored multiline draft", () => {
    const spy = vi.spyOn(autoGrowModule, "autoGrow");
    const value = "line one\nline two\nline three";
    const { unmount } = mountChat({ handle: "web/fix-login" });
    fireEvent.change(msg(), { target: { value } });
    unmount();
    spy.mockClear();
    mountChat({ handle: "web/fix-login" });
    expect(msg()).toHaveValue(value);
    expect(spy).toHaveBeenCalledWith(expect.any(HTMLTextAreaElement), true);
  });

  it("auto-grows the textarea when speech inserts multiline text", () => {
    const spy = vi.spyOn(autoGrowModule, "autoGrow");
    const real = useSpeechInputModule.useSpeechInput;
    let adapter: SpeechInputAdapter | undefined;
    vi.spyOn(useSpeechInputModule, "useSpeechInput").mockImplementation((h, a) => { adapter = a; return real(h, a); });
    mountChat({ handle: "web/fix-login" });
    spy.mockClear();
    act(() => adapter?.insertDelta("line one\nline two\nline three"));
    expect(msg()).toHaveValue("line one\nline two\nline three");
    expect(spy).toHaveBeenCalledWith(expect.any(HTMLTextAreaElement), false);
  });

  it("isolates composer drafts per task handle", () => {
    let view = mountChat({ handle: "web/task-a" });
    fireEvent.change(msg(), { target: { value: "alpha draft" } });
    view.unmount();
    view = mountChat({ handle: "web/task-b" });
    fireEvent.change(msg(), { target: { value: "beta draft" } });
    view.unmount();
    view = mountChat({ handle: "web/task-a" });
    expect(msg()).toHaveValue("alpha draft");
    view.unmount();
    mountChat({ handle: "web/task-b" });
    expect(msg()).toHaveValue("beta draft");
  });

  it("clears stored draft after a successful send", () => {
    const { unmount } = mountChat({ handle: "web/fix-login" });
    typeComposer("sent and cleared");
    unmount();
    mountChat({ handle: "web/fix-login" });
    expect(msg()).toHaveValue("");
  });

  it("persists unsent drafts in localStorage so they survive tab close", () => {
    const { unmount } = mountChat({ handle: "web/fix-login" });
    fireEvent.change(msg(), { target: { value: "survives tab close" } });
    unmount();
    expect(localStorage.getItem("ajax.web.session.composer.draft.web%2Ffix-login")).toBe("survives tab close");
    expect(sessionStorage.getItem("ajax.web.session.composer.draft.web%2Ffix-login")).toBeNull();
    mountChat({ handle: "web/fix-login" });
    expect(msg()).toHaveValue("survives tab close");
  });

  it("withdraws the host row for a follow-up restored after a reload", () => {
    localStorage.setItem("ajax.web.session.composer.queue.web%2Ffix-login", JSON.stringify({ text: "Next", clientMessageId: "cmid-restored" }));
    mountChat({ handle: "web/fix-login" });
    act(() => { chatH.emit?.({ type: "ready", model: "auto", busy: true, reset: false }); });
    flushRaf();
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(transport.withdrawQueuedPrompt).toHaveBeenCalledWith("cmid-restored");
    expect(screen.queryByTestId("session-queued")).not.toBeInTheDocument();
  });

  it("restores a queued follow-up after leaving and returning to the task", () => {
    const { unmount } = mountChat({ handle: "web/fix-login" });
    typeComposer("First");
    typeComposer("Next");
    unmount();
    mountChat({ handle: "web/fix-login" });
    act(() => { chatH.emit?.({ type: "ready", model: "auto", busy: true, reset: false }); });
    flushRaf();
    expect(queued()).toHaveTextContent("Next");
    expect(localStorage.getItem("ajax.web.session.composer.queue.web%2Ffix-login")).toContain("Next");
  });

  it("restores the failed prompt into the composer when a turn ends without an agent answer", () => {
    mountChat();
    typeComposer("Please fix the flaky test");
    expect(msg()).toHaveValue("");
    transport.sendPrompt.mockClear();
    send({ type: "turn_end", stopReason: "error" });
    expect(msg()).toHaveValue("Please fix the flaky test");
    expect(screen.getByTestId("session-note-error")).toBeInTheDocument();
    expect(transport.sendPrompt).not.toHaveBeenCalled();
  });

  it("does not overwrite a non-empty composer draft when a turn fails", () => {
    localStorage.setItem("ajax.web.session.composer.draft.web%2Ffix-login", "operator replacement");
    mountChat();
    expect(msg()).toHaveValue("operator replacement");
    act(() => { chatH.emit?.({ type: "ready", model: "auto", busy: true, reset: false }); });
    send({ type: "message", role: "user", text: "sent prompt", itemId: "u1" });
    transport.sendPrompt.mockClear();
    send({ type: "turn_end", stopReason: "error" });
    expect(msg()).toHaveValue("operator replacement");
    expect(transport.sendPrompt).not.toHaveBeenCalled();
  });

  it("does not restore the prompt when the agent already answered before the error", () => {
    mountChat();
    typeComposer("go");
    send({ type: "message", role: "agent", text: "Partial answer before disconnect", itemId: "a1" });
    transport.sendPrompt.mockClear();
    send({ type: "turn_end", stopReason: "error" });
    expect(msg()).toHaveValue("");
    expect(transport.sendPrompt).not.toHaveBeenCalled();
  });

  it("restores a failed prompt only once even if the operator clears the composer", () => {
    mountChat({ handle: "web/fix-login" });
    typeComposer("retry me");
    send({ type: "turn_end", stopReason: "error" });
    expect(msg()).toHaveValue("retry me");
    fireEvent.change(msg(), { target: { value: "" } });
    flushRaf();
    expect(msg()).toHaveValue("");
    expect(localStorage.getItem("ajax.web.session.composer.draft.web%2Ffix-login")).toBeNull();
  });

  it("persists a restored failed prompt in localStorage", () => {
    mountChat({ handle: "web/fix-login" });
    typeComposer("survives reload");
    send({ type: "turn_end", stopReason: "error" });
    expect(localStorage.getItem("ajax.web.session.composer.draft.web%2Ffix-login")).toBe("survives reload");
  });
});

describe("ChatComposer transcript durability gate", () => {
  it("disables Send and shows a durability notice when transcriptError is set", () => {
    renderGate({ transcriptError: "forced append failure" });
    expect(screen.getByTestId("session-transcript-notice")).toHaveTextContent("forced append failure");
    expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  });

  it("shows the can't-start placeholder and disables the textarea when the session failed (#1633)", () => {
    renderGate({ connected: false, failed: true, promptingEnabled: true, everOpened: false });
    const textarea = msg();
    expect(textarea).toHaveAttribute("placeholder", "Can't start the session");
    expect(textarea).toBeDisabled();
  });

  it("keeps /clear sendable while prompting is blocked", () => {
    const sendPrompt = vi.fn();
    const sendClear = vi.fn();
    renderGate({ transcriptError: "forced append failure", sendPrompt, sendClear });
    fireEvent.change(msg(), { target: { value: "/clear" } });
    expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
    fireEvent.keyDown(msg(), { key: "Enter", shiftKey: false });
    expect(sendClear).toHaveBeenCalledOnce();
    expect(sendPrompt).not.toHaveBeenCalled();
  });
});