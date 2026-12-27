import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { Profiler, StrictMode } from "react";
import { render, screen, fireEvent, waitFor, act } from "@testing-library/react";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { readOrderedStylesSource } from "@/shared/lib/styleSources";
import type { BrowserTaskCard } from "@/shared/lib/types";
import NewTaskSheet, { conflictForExistingTask, resetNewTaskDraftTitle } from "./NewTaskSheet";
import newTaskSheetSource from "./NewTaskSheet.tsx?raw";
import * as api from "@/shared/lib/api";

const here = dirname(fileURLToPath(import.meta.url));
const stylesSource = readOrderedStylesSource(join(here, "../.."));

const repos = [{ name: "web" }, { name: "api" }, { name: "demo" }];

function taskCard(handle: string, status: BrowserTaskCard["status"]): BrowserTaskCard {
  const [repo] = handle.split("/");
  return {
    id: handle,
    qualified_handle: handle,
    repo: repo ?? "web",
    title: handle,
    status,
    last_activity_unix_secs: 0,
    actions: [],
  };
}

function mockTaskAlreadyExists(handle: string) {
  const message = `task already exists: ${handle}`;
  return vi.fn().mockResolvedValue({
    ok: false,
    response: { ok: false, error: message },
    error: new api.ApiError("conflict", message, 409),
  });
}

const CATALOG = {
  models: [
    { id: "gpt-5.6-sol[low]", label: "GPT-5.6-Sol (low)" },
    { id: "gpt-5.6-sol[high]", label: "GPT-5.6-Sol (high)" },
  ],
  default: "gpt-5.6-sol[low]",
};

const CATALOG_WITH_REASONING = {
  models: [
    { id: "opus", label: "Opus" },
    { id: "haiku", label: "Haiku" },
  ],
  default: "opus",
  reasoning: {
    id: "effort",
    label: "Effort",
    default: "high",
    options: [
      { id: "low", label: "Low" },
      { id: "high", label: "High" },
    ],
  },
};

function stubCatalog(catalog: unknown = CATALOG) {
  vi.stubGlobal(
    "fetch",
    vi.fn().mockResolvedValue({ ok: true, json: async () => catalog }),
  );
}

const taskForm = () => screen.getByRole("form", { name: "New task" });

async function goToModelStep() {
  fireEvent.submit(taskForm());
  return screen.findByTestId("new-task-model-page");
}

function fillTitle(title = "Fix login") {
  fireEvent.input(screen.getByLabelText("Title"), { target: { value: title } });
}

async function submitFromModelStep() {
  fireEvent.submit(taskForm());
  await waitFor(() => expect(api.startTask).toHaveBeenCalled());
}

beforeEach(() => {
  localStorage.clear();
  resetNewTaskDraftTitle();
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("NewTaskSheet", () => {
  it("opens with expected shell affordances and dialog semantics", () => {
    render(<NewTaskSheet repos={repos} />);
    expect(screen.getByTestId("new-task-sheet")).toHaveAttribute("id", "new-task-sheet");
    expect(screen.getByTestId("new-task-sheet")).toHaveFocus();
    expect(screen.getByLabelText("Title")).toHaveAttribute("enterkeyhint", "go");
    expect(screen.getByRole("dialog", { name: "New task" })).toHaveAttribute("aria-modal", "true");
  });

  it("uses fullscreen layer scrolling and keeps model extras outside the list (#1004)", () => {
    expect(newTaskSheetSource).toMatch(/FullscreenLayer/);
    expect(newTaskSheetSource).not.toMatch(/--app-height|--app-top/);
    expect(stylesSource).toMatch(/\.sheet-card\s*\{[^}]*overflow-y:\s*auto/);
    expect(stylesSource).toMatch(/\.sheet-card\s*\{[^}]*max-height:\s*calc\(100% - 40px\)/);
    const layerCss = stylesSource.match(/\.fullscreen-layer\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(layerCss).toMatch(/position:\s*fixed/);
    expect(layerCss).toMatch(/top:\s*var\(--app-top,\s*var\(--app-band-top,\s*0px\)\)/);
    expect(layerCss).toMatch(
      /height:\s*var\(--app-height,\s*var\(--app-band-height,\s*100dvh\)\)/,
    );
    expect(layerCss).not.toMatch(/bottom:\s*max/);
    expect(newTaskSheetSource).toMatch(/is-model-step/);
    const modelStep = stylesSource.match(/\.sheet-card\.is-model-step\s*\{([^}]*)\}/)?.[1] ?? "";
    const modelList =
      stylesSource.match(/\.sheet-card\.is-model-step \.model-picker\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(modelStep).toMatch(/overflow:\s*hidden/);
    expect(modelStep).toMatch(/flex-direction:\s*column/);
    expect(modelList).toMatch(/min-height:\s*0/);
    expect(modelList).toMatch(/max-height:\s*none/);
    expect(modelList).not.toMatch(/46vh/);
    const extras = stylesSource.match(/\.model-picker-extras\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(extras).toMatch(/z-index:\s*1/);
    expect(extras).toMatch(/position:\s*relative/);
    expect(extras).toMatch(/pointer-events:\s*auto/);
    const baseModelPicker =
      stylesSource.match(/\.sheet-card \.model-picker\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(baseModelPicker).toMatch(/overflow-y:\s*auto/);
    expect(baseModelPicker).toMatch(/overscroll-behavior:\s*contain/);
    expect(baseModelPicker).toMatch(/-webkit-overflow-scrolling:\s*touch/);
    expect(modelList).not.toMatch(/pointer-events:\s*none/);
  });

  it("offers every supported agent including pi", () => {
    render(<NewTaskSheet repos={repos} />);
    expect(screen.getByRole("radio", { name: "Codex" })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Claude" })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Cursor" })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Pi" })).toBeInTheDocument();
    expect(newTaskSheetSource).toMatch(/role="radiogroup"/);
    expect(newTaskSheetSource).not.toMatch(/<select id="new-task-agent"/);
  });

  it.each([
    ["pi agent", "Pi", true, { agent: "pi", orchestration_chat: true }],
    ["orchestration off", undefined, false, { orchestration_chat: undefined }],
  ] as const)(
    "submits with %s",
    async (_label, agentLabel, orchestrationChat, expectedFields) => {
      stubCatalog();
      const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
      render(<NewTaskSheet repos={repos} orchestrationChat={orchestrationChat} />);
      fillTitle();
      if (agentLabel) {
        fireEvent.click(screen.getByRole("radio", { name: agentLabel }));
      }
      await goToModelStep();
      fireEvent.submit(taskForm());
      await waitFor(() => expect(spy).toHaveBeenCalled());
      for (const [key, value] of Object.entries(expectedFields)) {
        expect(spy.mock.calls[0][0][key as keyof typeof expectedFields]).toBe(value);
      }
    },
  );

  it("moves to a model page listing what the chosen harness advertises", async () => {
    stubCatalog();
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    fireEvent.click(screen.getByRole("radio", { name: "Codex" }));

    expect(screen.queryByTestId("new-task-model-page")).not.toBeInTheDocument();
    await goToModelStep();

    expect(await screen.findByRole("radio", { name: /GPT-5.6-Sol \(high\)/ })).toBeInTheDocument();
    expect(String(vi.mocked(globalThis.fetch).mock.calls[0]?.[0])).toContain("agent=codex");
  });

  it("#1612 keeps the sheet at least as tall as the task step on the model step", async () => {
    stubCatalog();
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    Object.defineProperty(taskForm(), "offsetHeight", { configurable: true, value: 412 });

    await goToModelStep();

    expect(taskForm().style.minHeight).toBe("412px");
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(taskForm().style.minHeight).toBe("");
  });

  it.each([
    [
      "harness default and submits the picked model",
      CATALOG,
      "Codex",
      async () => {
        const preselected = await screen.findByRole("radio", { name: /GPT-5.6-Sol \(low\)/ });
        expect(preselected).toHaveAttribute("aria-checked", "true");
        fireEvent.click(screen.getByRole("radio", { name: /GPT-5.6-Sol \(high\)/ }));
      },
      "gpt-5.6-sol[high]",
    ],
    [
      "harness reasoning level and sends it with the model",
      CATALOG_WITH_REASONING,
      "Claude",
      async () => {
        expect(await screen.findByRole("radio", { name: "High" })).toHaveAttribute(
          "aria-checked",
          "true",
        );
        fireEvent.click(screen.getByRole("radio", { name: "Low" }));
      },
      "opus|effort=low",
    ],
    [
      "reasoning level when the model changes",
      CATALOG_WITH_REASONING,
      "Claude",
      async () => {
        fireEvent.click(await screen.findByRole("radio", { name: "Low" }));
        fireEvent.click(screen.getByRole("radio", { name: "Haiku" }));
      },
      "haiku|effort=low",
    ],
    [
      "pipe-form Cursor session_model with Fast off by default (#979)",
      {
        models: [
          { id: "auto", label: "Auto" },
          { id: "composer-2.5", label: "Composer 2.5", hasFast: true },
          { id: "grok-4.6", label: "Grok 4.6", efforts: ["high"], hasFast: true },
        ],
        default: "cursor-grok-4.6-high",
      },
      "Cursor",
      async () => {
        fireEvent.click(await screen.findByRole("radio", { name: "On" }));
      },
      "grok-4.6|effort=high|fast=true",
    ],
    [
      "lets Cursor Grok effort be chosen before Start (#1004)",
      {
        models: [
          { id: "auto", label: "Auto" },
          {
            id: "grok-4.6",
            label: "Grok 4.6",
            efforts: ["low", "medium", "high", "xhigh"],
            hasFast: true,
          },
        ],
        default: "cursor-grok-4.6-high",
      },
      "Cursor",
      async () => {
        expect(await screen.findByTestId("model-effort")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("radio", { name: "Low" }));
      },
      "grok-4.6|effort=low|fast=false",
    ],
  ] as const)(
    "%s",
    async (_label, catalog, agent, beforeSubmit, expectedModel) => {
      stubCatalog(catalog);
      const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
      render(<NewTaskSheet repos={repos} />);
      fillTitle();
      fireEvent.click(screen.getByRole("radio", { name: agent }));
      await goToModelStep();
      await beforeSubmit();
      await submitFromModelStep();
      expect(spy.mock.calls[0][0].model).toBe(expectedModel);
    },
  );

  it("offers no reasoning row for a harness that has none", async () => {
    stubCatalog();
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    await goToModelStep();
    await screen.findByRole("radio", { name: /GPT-5.6-Sol \(low\)/ });
    expect(screen.queryByTestId("model-reasoning")).not.toBeInTheDocument();
  });

  it("shows why a harness could not be read instead of an empty list", async () => {
    stubCatalog({
      models: [],
      default: "",
      error: "codex-acp is not installed — npm install -g @agentclientprotocol/codex-acp",
    });
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
    await goToModelStep();

    expect(await screen.findByTestId("model-catalog-error")).toHaveTextContent(
      "codex-acp is not installed",
    );
  });

  it("Back returns to the task page without starting anything", async () => {
    stubCatalog();
    const spy = vi.spyOn(api, "startTask");
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    await goToModelStep();

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.getByLabelText("Title")).toHaveValue("Fix login");
    expect(screen.queryByTestId("new-task-model-page")).not.toBeInTheDocument();
    expect(spy).not.toHaveBeenCalled();
  });

  it("sends no model when the harness advertises none", async () => {
    stubCatalog({ models: [], default: "" });
    const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    fireEvent.click(screen.getByRole("radio", { name: "Claude" }));
    await goToModelStep();
    await submitFromModelStep();
    expect(spy.mock.calls[0][0].model).toBeUndefined();
  });

  it("preselects the matching repo for the selected project", () => {
    render(<NewTaskSheet repos={repos} selectedProject="api" />);
    expect(screen.getByLabelText("Repository")).toHaveValue("api");
  });

  it("dismisses when the grabber is dragged down past the threshold", () => {
    const onClose = vi.fn();
    render(<NewTaskSheet repos={repos} onClose={onClose} />);
    const grab = screen.getByTestId("sheet-grab");

    const touch = (type: string, clientY: number) => {
      const event = new Event(type, { bubbles: true });
      Object.defineProperty(event, "touches", { value: [{ clientY }] });
      return event;
    };
    grab.dispatchEvent(touch("touchstart", 0));
    grab.dispatchEvent(touch("touchmove", 300));
    grab.dispatchEvent(new Event("touchend"));

    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("#1656 does not re-render the sheet on touchmove and paints the offset per frame", () => {
    const queued: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => queued.push(cb));
    vi.stubGlobal("cancelAnimationFrame", () => {});
    const onRender = vi.fn();
    render(
      <Profiler id="new-task-sheet" onRender={onRender}>
        <NewTaskSheet repos={repos} onClose={vi.fn()} />
      </Profiler>,
    );
    const grab = screen.getByTestId("sheet-grab");
    const touch = (type: string, clientY: number) => {
      const event = new Event(type, { bubbles: true });
      Object.defineProperty(event, "touches", { value: [{ clientY }] });
      return event;
    };
    grab.dispatchEvent(touch("touchstart", 0));
    const rendersBeforeMoves = onRender.mock.calls.length;
    grab.dispatchEvent(touch("touchmove", 10));
    grab.dispatchEvent(touch("touchmove", 20));
    grab.dispatchEvent(touch("touchmove", 30));

    expect(onRender.mock.calls.length).toBe(rendersBeforeMoves);
    expect(queued).toHaveLength(1);
    const card = taskForm();
    expect(card.style.transform).toBe("");
    act(() => queued.forEach((cb) => cb(0)));
    expect(card.style.transform).toBe("translateY(30px)");
  });

  it("rejects an empty title locally without calling the API and clears the error once typed", () => {
    const spy = vi.spyOn(api, "startTask");
    render(<NewTaskSheet repos={repos} />);
    fireEvent.submit(taskForm());
    expect(screen.getByText("Add a title")).toBeInTheDocument();
    fillTitle();
    expect(screen.queryByText("Add a title")).not.toBeInTheDocument();
    expect(spy).not.toHaveBeenCalled();
  });

  it("adopts the first repository when repository data arrives after opening", async () => {
    stubCatalog();
    const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    const { rerender } = render(<NewTaskSheet repos={[]} />);

    rerender(<NewTaskSheet repos={repos} />);
    fillTitle("Late repos");
    await goToModelStep();
    await submitFromModelStep();
    expect(spy.mock.calls[0][0].repo).toBe("web");
  });

  it("#855 does not navigate when Start succeeds after the sheet unmounts", async () => {
    stubCatalog();
    const cockpit = {
      backend: { authority: "host-native", control_enabled: true },
      repos: { repos: [] },
      cards: [],
      inbox: { items: [] },
    };
    let resolveStart!: (value: Awaited<ReturnType<typeof api.startTask>>) => void;
    const pending = new Promise<Awaited<ReturnType<typeof api.startTask>>>((resolve) => {
      resolveStart = resolve;
    });
    vi.spyOn(api, "startTask").mockReturnValue(pending as never);
    const onCockpit = vi.fn();
    const onOpenTask = vi.fn();
    const onClose = vi.fn();
    const { unmount } = render(
      <NewTaskSheet
        repos={repos}
        onCockpit={onCockpit}
        onOpenTask={onOpenTask}
        onClose={onClose}
      />,
    );
    fillTitle();
    await goToModelStep();
    fireEvent.submit(taskForm());
    unmount();
    resolveStart({ ok: true, response: { cockpit } });
    await waitFor(() => expect(onCockpit).toHaveBeenCalledWith(cockpit));
    expect(onOpenTask).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it.each([
    ["after StrictMode remount", true],
    ["on successful start", false],
  ] as const)("#855 opens the new task route %s", async (_label, strict) => {
    vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    const onOpenTask = vi.fn();
    const onClose = vi.fn();
    const sheet = <NewTaskSheet repos={repos} onOpenTask={onOpenTask} onClose={onClose} />;
    render(strict ? <StrictMode>{sheet}</StrictMode> : sheet);
    fillTitle("Fix Login");
    await goToModelStep();
    fireEvent.submit(taskForm());
    await waitFor(() => expect(onOpenTask).toHaveBeenCalledWith("web/fix-login"));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("submits with a request id and applies the refreshed cockpit on success", async () => {
    const cockpit = {
      backend: { authority: "host-native", control_enabled: true },
      repos: { repos: [] },
      cards: [],
      inbox: { items: [] },
    };
    const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: { cockpit } });
    const onCockpit = vi.fn();
    const onClose = vi.fn();
    render(<NewTaskSheet repos={repos} onCockpit={onCockpit} onClose={onClose} />);
    fillTitle();
    await goToModelStep();
    await submitFromModelStep();
    const arg = spy.mock.calls[0][0];
    expect(arg.title).toBe("Fix login");
    expect(arg.request_id).toEqual(expect.any(String));
    expect(arg.request_id.length).toBeGreaterThan(0);
    expect(onCockpit).toHaveBeenCalledWith(cockpit);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it.each([
    ["failed", "error", /An earlier attempt to start this task failed/],
    ["active", "running", /A task with this name already exists/],
  ] as const)(
    "#1832 offers to open an existing %s task instead of a dead-end error",
    async (_label, status, message) => {
      stubCatalog();
      const handle = "demo/hello-world";
      vi.spyOn(api, "startTask").mockImplementation(mockTaskAlreadyExists(handle));
      const onOpenTask = vi.fn();
      const onClose = vi.fn();
      render(
        <NewTaskSheet
          repos={repos}
          cards={[taskCard(handle, status)]}
          onOpenTask={onOpenTask}
          onClose={onClose}
        />,
      );
      fillTitle("Hello World");
      fireEvent.change(screen.getByLabelText("Repository"), { target: { value: "demo" } });
      await goToModelStep();
      fireEvent.submit(taskForm());
      const conflict = await screen.findByTestId("new-task-existing-conflict");
      expect(conflict).toHaveTextContent(message);
      expect(screen.queryByText(`task already exists: ${handle}`)).not.toBeInTheDocument();
      fireEvent.click(screen.getByTestId("new-task-open-existing"));
      expect(onOpenTask).toHaveBeenCalledWith(handle);
      expect(onClose).toHaveBeenCalledOnce();
    },
  );

  it("conflictForExistingTask maps cockpit card status to failed vs duplicate copy", () => {
    const cards = [taskCard("demo/hello-world", "error")];
    expect(conflictForExistingTask("task already exists: demo/hello-world", cards)?.failed).toBe(
      true,
    );
    expect(
      conflictForExistingTask("task already exists: demo/hello-world", [
        taskCard("demo/hello-world", "idle"),
      ])?.failed,
    ).toBe(false);
    expect(conflictForExistingTask("Repo busy", cards)).toBeNull();
  });

  it.each([
    ["Repo busy", vi.fn().mockResolvedValue({
      ok: false,
      response: { error: "Repo busy" },
      error: new api.ApiError("http", "Repo busy", 500),
    })],
    ["network", vi.fn().mockRejectedValue(new Error("network"))],
  ] as const)("renders a %s error and keeps the sheet open", async (message, mock) => {
    vi.spyOn(api, "startTask").mockImplementation(mock);
    const onClose = vi.fn();
    render(<NewTaskSheet repos={repos} onClose={onClose} />);
    fillTitle("x");
    await goToModelStep();
    fireEvent.submit(taskForm());
    const expected =
      message === "network" ? "Action failed — network error" : "Repo busy";
    expect(await screen.findByText(expected)).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("closes when Escape is pressed on the dialog", () => {
    const onClose = vi.fn();
    render(<NewTaskSheet repos={repos} onClose={onClose} />);
    fireEvent.keyDown(screen.getByTestId("new-task-sheet"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("closes on a backdrop click but not on a click inside the card", () => {
    const onClose = vi.fn();
    render(<NewTaskSheet repos={repos} onClose={onClose} />);
    fireEvent.click(screen.getByRole("heading", { name: "New task" }));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("new-task-sheet"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps the agent picker a single tab stop and moves selection with arrow keys", () => {
    render(<NewTaskSheet repos={repos} />);
    expect(screen.getByRole("radio", { name: "Codex" })).toHaveAttribute("tabindex", "0");
    expect(screen.getByRole("radio", { name: "Claude" })).toHaveAttribute("tabindex", "-1");
    expect(screen.getByRole("radio", { name: "Cursor" })).toHaveAttribute("tabindex", "-1");
    expect(screen.getByRole("radio", { name: "Pi" })).toHaveAttribute("tabindex", "-1");
    fireEvent.keyDown(screen.getByRole("radio", { name: "Codex" }), { key: "ArrowRight" });
    expect(screen.getByRole("radio", { name: "Claude" })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("radio", { name: "Claude" })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole("radio", { name: "Claude" }), { key: "ArrowLeft" });
    fireEvent.keyDown(screen.getByRole("radio", { name: "Codex" }), { key: "ArrowLeft" });
    expect(screen.getByRole("radio", { name: "Pi" })).toHaveAttribute("aria-checked", "true");
  });

  it("restores focus to the opener when the sheet unmounts", () => {
    const opener = document.createElement("button");
    opener.textContent = "Open new task";
    document.body.appendChild(opener);
    opener.focus();
    expect(opener).toHaveFocus();

    const { unmount } = render(<NewTaskSheet repos={repos} />);
    unmount();

    expect(opener).toHaveFocus();
    opener.remove();
  });

  it("#1630 keeps a typed title when the sheet is dismissed, and clears it after a successful start", async () => {
    vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    const { unmount } = render(<NewTaskSheet repos={repos} />);
    fillTitle("Draft me");
    unmount();

    const view = render(<NewTaskSheet repos={repos} />);
    expect(screen.getByLabelText("Title")).toHaveValue("Draft me");

    await goToModelStep();
    await submitFromModelStep();
    view.unmount();

    render(<NewTaskSheet repos={repos} />);
    expect(screen.getByLabelText("Title")).toHaveValue("");
  });

  it("#1630 reads Starting… and stays disabled while the start request is pending", async () => {
    let resolveStart!: (value: Awaited<ReturnType<typeof api.startTask>>) => void;
    const pending = new Promise<Awaited<ReturnType<typeof api.startTask>>>((resolve) => {
      resolveStart = resolve;
    });
    vi.spyOn(api, "startTask").mockReturnValue(pending as never);
    render(<NewTaskSheet repos={repos} />);
    fillTitle("Draft me");
    await goToModelStep();
    fireEvent.submit(taskForm());

    const button = await screen.findByRole("button", { name: "Starting…" });
    expect(button).toBeDisabled();

    resolveStart({ ok: true, response: {} });
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Starting…" })).not.toBeInTheDocument(),
    );
  });

  it("derives the title from a message and sends it as prompt when orchestrationChat is on", async () => {
    stubCatalog();
    const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    render(<NewTaskSheet repos={repos} orchestrationChat />);
    fireEvent.input(screen.getByLabelText("Message"), {
      target: { value: "  Fix   login flow for users  \nSecond line is not the title" },
    });
    expect(screen.getByLabelText("Title")).toHaveAttribute(
      "placeholder",
      "Fix login flow for users",
    );
    await goToModelStep();
    await submitFromModelStep();
    expect(spy.mock.calls[0][0].title).toBe("Fix login flow for users");
    expect(spy.mock.calls[0][0].prompt).toBe("Fix   login flow for users  \nSecond line is not the title");
  });

  it("lets a typed title win over the derived title", async () => {
    stubCatalog();
    const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    render(<NewTaskSheet repos={repos} orchestrationChat />);
    fireEvent.input(screen.getByLabelText("Message"), {
      target: { value: "Fix the login flow" },
    });
    fillTitle("Custom title");
    await goToModelStep();
    await submitFromModelStep();
    expect(spy.mock.calls[0][0].title).toBe("Custom title");
    expect(spy.mock.calls[0][0].prompt).toBe("Fix the login flow");
  });

  it("sends no prompt key when the message is blank", async () => {
    stubCatalog();
    const spy = vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    render(<NewTaskSheet repos={repos} orchestrationChat />);
    fillTitle();
    await goToModelStep();
    await submitFromModelStep();
    expect("prompt" in spy.mock.calls[0][0]).toBe(false);
  });

  it("shows no Message field without orchestrationChat", () => {
    render(<NewTaskSheet repos={repos} />);
    expect(screen.queryByLabelText("Message")).not.toBeInTheDocument();
    expect(screen.queryByPlaceholderText("What should the agent do?")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Title")).toHaveAttribute("placeholder", "Short title");
  });

  it("keeps a typed message when dismissed and clears it after a successful start", async () => {
    vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    const { unmount } = render(<NewTaskSheet repos={repos} orchestrationChat />);
    fireEvent.input(screen.getByLabelText("Message"), {
      target: { value: "Draft message" },
    });
    unmount();
    const view = render(<NewTaskSheet repos={repos} orchestrationChat />);
    expect(screen.getByLabelText("Message")).toHaveValue("Draft message");
    await goToModelStep();
    await submitFromModelStep();
    view.unmount();
    render(<NewTaskSheet repos={repos} orchestrationChat />);
    expect(screen.getByLabelText("Message")).toHaveValue("");
  });
});

describe("NewTaskSheet remembered defaults", () => {
  afterEach(() => localStorage.clear());

  it.each([
    [
      "restores the last-used agent and repo",
      { agent: "cursor", repo: "api" },
      undefined,
      { agent: "Cursor", repo: "api" },
    ],
    [
      "prefers the selected project over the remembered repo",
      { repo: "web" },
      "api",
      { agent: "Codex", repo: "api" },
    ],
    [
      "ignores a remembered repo that is no longer configured",
      { repo: "gone", agent: "not-an-agent" },
      undefined,
      { agent: "Codex", repo: "web" },
    ],
  ] as const)("%s", (_label, storage, selectedProject, expected) => {
    for (const [key, value] of Object.entries(storage)) {
      localStorage.setItem(`ajax.newTask.${key}`, value);
    }
    render(<NewTaskSheet repos={repos} selectedProject={selectedProject} />);
    expect(screen.getByRole("radio", { name: expected.agent })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(screen.getByLabelText("Repository")).toHaveValue(expected.repo);
  });

  it("does not preselect a model remembered from another harness's chat", async () => {
    localStorage.setItem("ajax.web.session.model", "claude-opus-5-5");
    stubCatalog();
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    fireEvent.click(screen.getByRole("radio", { name: "Codex" }));
    await goToModelStep();

    expect(await screen.findByRole("radio", { name: /GPT-5.6-Sol \(low\)/ })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    expect(
      screen.queryByRole("radio", { name: /claude-opus-5-5/, checked: true }),
    ).toBeNull();
  });

  it("remembers the agent and repo after a successful start", async () => {
    vi.spyOn(api, "startTask").mockResolvedValue({ ok: true, response: {} });
    render(<NewTaskSheet repos={repos} />);
    fillTitle();
    fireEvent.click(screen.getByRole("radio", { name: "Pi" }));
    await goToModelStep();
    fireEvent.submit(taskForm());
    await waitFor(() => expect(localStorage.getItem("ajax.newTask.agent")).toBe("pi"));
    expect(localStorage.getItem("ajax.newTask.repo")).toBe("web");
  });

  it("posts startTask only once under rapid double submit", async () => {
    stubCatalog();
    let resolveFirst!: (value: { ok: boolean; response: object }) => void;
    const pending = new Promise<{ ok: boolean; response: object }>((resolve) => {
      resolveFirst = resolve;
    });
    const spy = vi.spyOn(api, "startTask").mockReturnValue(pending as never);
    render(<NewTaskSheet repos={repos} />);
    fillTitle("Chaos duplicate");
    await goToModelStep();
    const form = taskForm();
    fireEvent.submit(form);
    fireEvent.submit(form);
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
    resolveFirst({ ok: true, response: {} });
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
  });
});