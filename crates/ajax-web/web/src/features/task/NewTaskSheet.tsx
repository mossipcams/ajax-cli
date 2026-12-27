import { useEffect, useRef, useState, type FormEvent, type MouseEvent } from "react";
import type { BrowserCockpitView, BrowserTaskCard, RepoSummary } from "@/shared/lib/types";
import { startTaskHandle } from "./taskSlug";
import { useStartTaskMutation } from "./useStartTaskMutation";
import { useSheetDrag } from "@/shared/hooks/useSheetDrag";
import { useSheetExit } from "@/shared/hooks/useSheetExit";
import FullscreenLayer from "@/shared/ui/FullscreenLayer";
import { Button } from "@/shared/ui/button";
import { Sheet, SheetContent, SheetTitle } from "@/shared/ui/sheet";
import ModelPicker from "./ModelPicker";
import { AGENTS, agentLabel } from "./agents";

interface ExistingTaskConflict {
  handle: string;
  failed: boolean;
}

interface Props {
  repos: RepoSummary[];
  cards?: BrowserTaskCard[];
  selectedProject?: string | null;
  orchestrationChat?: boolean;
  onClose?: () => void;
  onCockpit?: (cockpit: BrowserCockpitView) => void;
  onOpenTask?: (handle: string, cockpit?: BrowserCockpitView) => void;
}

const TASK_ALREADY_EXISTS = /^task already exists:\s*(.+)$/i;

export function conflictForExistingTask(
  message: string,
  cards: BrowserTaskCard[] | undefined,
): ExistingTaskConflict | null {
  const match = TASK_ALREADY_EXISTS.exec(message.trim());
  if (!match) return null;
  const handle = match[1]!.trim();
  const card = cards?.find((entry) => entry.qualified_handle === handle);
  return { handle, failed: card?.status === "error" };
}

const LAST_AGENT_KEY = "ajax.newTask.agent";
const LAST_REPO_KEY = "ajax.newTask.repo";
const LAST_MODEL_KEY_PREFIX = "ajax.newTask.model.";

let draftTitle = "";
let draftMessage = "";

export function resetNewTaskDraftTitle() {
  draftTitle = "";
  draftMessage = "";
}

function titleFromMessage(message: string): string {
  const firstLine = message.split(/\r?\n/).find((line) => line.trim().length > 0) ?? "";
  const words = firstLine.trim().split(/\s+/).filter(Boolean).slice(0, 6);
  let result = "";
  for (const word of words) {
    const candidate = result ? `${result} ${word}` : word;
    if (candidate.length > 50) {
      if (!result) result = word.slice(0, 50);
      break;
    }
    result = candidate;
  }
  return result;
}

function readPref(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function initialRepo(repos: RepoSummary[], selectedProject: string | null): string {
  if (selectedProject && repos.some((r) => r.name === selectedProject)) return selectedProject;
  const remembered = readPref(LAST_REPO_KEY);
  if (remembered && repos.some((r) => r.name === remembered)) return remembered;
  return repos[0]?.name ?? "";
}

function initialAgent(): string {
  const remembered = readPref(LAST_AGENT_KEY);
  return AGENTS.some((option) => option.value === remembered) ? remembered! : "codex";
}

function agentForArrowKey(current: string, key: string): string | null {
  const index = AGENTS.findIndex((option) => option.value === current);
  const delta =
    key === "ArrowRight" || key === "ArrowDown" ? 1
    : key === "ArrowLeft" || key === "ArrowUp" ? -1
    : 0;
  if (index < 0 || delta === 0) return null;
  return AGENTS[(index + delta + AGENTS.length) % AGENTS.length]!.value;
}

export default function NewTaskSheet({
  repos,
  cards,
  selectedProject = null,
  orchestrationChat = false,
  onClose,
  onCockpit,
  onOpenTask,
}: Props) {
  const [repo, setRepo] = useState(() => initialRepo(repos, selectedProject));
  const [title, setTitle] = useState(() => draftTitle);
  const [message, setMessage] = useState(() => draftMessage);
  const [agent, setAgent] = useState(initialAgent);
  const [step, setStep] = useState<"task" | "model">("task");
  const [model, setModel] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [existingConflict, setExistingConflict] = useState<ExistingTaskConflict | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const mountedRef = useRef(true);
  const { scrimRef, cardRef, requestClose } = useSheetExit<HTMLFormElement>(() => onClose?.());
  const grabRef = useRef<HTMLDivElement>(null);
  const startTaskMutation = useStartTaskMutation();
  const effectiveTitle = title.trim() || (orchestrationChat ? titleFromMessage(message) : "");

  useEffect(() => {
    if (repos.length && !repos.some((option) => option.name === repo)) {
      setRepo(initialRepo(repos, selectedProject));
    }
  }, [repo, repos, selectedProject]);

  useEffect(() => {
    mountedRef.current = true;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    scrimRef.current?.focus();
    return () => {
      mountedRef.current = false;
      opener?.focus();
    };
  }, [scrimRef]);

  useSheetDrag(grabRef, {
    onDismiss: requestClose,
    target: cardRef,
  });

  function savePrefs() {
    try {
      localStorage.setItem(LAST_AGENT_KEY, agent);
      localStorage.setItem(LAST_REPO_KEY, repo);
      localStorage.setItem(`${LAST_MODEL_KEY_PREFIX}${agent}`, model);
    } catch {
    }
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (submittingRef.current) return;
    if (!repo) {
      setError("Pick a repository first");
      return;
    }
    if (!effectiveTitle) {
      setError(
        orchestrationChat && !title.trim() && !message.trim()
          ? "Add a message or a title"
          : "Add a title",
      );
      return;
    }
    setError(null);
    setExistingConflict(null);
    if (step === "task") {
      const card = cardRef.current;
      if (card) card.style.minHeight = `${card.offsetHeight}px`;
      setModel("");
      setStep("model");
      return;
    }
    submittingRef.current = true;
    setSubmitting(true);
    try {
      const result = await startTaskMutation.mutateAsync({
        repo,
        title: effectiveTitle,
        agent,
        ...(model ? { model } : {}),
        ...(orchestrationChat ? { orchestration_chat: true } : {}),
        ...(orchestrationChat && message.trim() ? { prompt: message.trim() } : {}),
      });
      if (result.ok) {
        draftTitle = "";
        draftMessage = "";
      }
      if (!mountedRef.current) {
        if (result.ok && result.response.cockpit) onCockpit?.(result.response.cockpit);
        return;
      }
      if (result.response.cockpit) onCockpit?.(result.response.cockpit);
      if (!result.ok) {
        const message =
          result.error?.message ?? result.response.error ?? "Action failed";
        const conflict = conflictForExistingTask(message, cards);
        if (conflict) {
          setExistingConflict(conflict);
          setError(null);
        } else {
          setExistingConflict(null);
          setError(message);
        }
        return;
      }
      savePrefs();
      const handle = startTaskHandle(repo, effectiveTitle);
      if (result.response.cockpit) onOpenTask?.(handle, result.response.cockpit);
      else onOpenTask?.(handle);
      onClose?.();
    } catch {
      setError("Action failed — network error");
    } finally {
      submittingRef.current = false;
      setSubmitting(false);
    }
  }

  function handleBackdropClick(event: MouseEvent<HTMLDivElement>) {
    if (event.target === event.currentTarget) requestClose();
  }

  return (
    <FullscreenLayer zIndex={50}>
      <Sheet
        open
        onOpenChange={(open) => {
          if (!open) requestClose();
        }}
      >
        <SheetContent
          asChild
          aria-describedby={undefined}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
          }}
        >
          {}
          {}
          {/* eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-noninteractive-element-interactions */}
          <div
            id="new-task-sheet"
            data-testid="new-task-sheet"
            role="dialog"
            aria-modal="true"
            tabIndex={-1}
            ref={scrimRef}
            onClick={handleBackdropClick}
          >
            <form
              className={`sheet-card${step === "model" ? " is-model-step" : ""}`}
              ref={cardRef}
              aria-label="New task"
              autoComplete="off"
              onSubmit={submit}
            >
              <div
                className="sheet-grab"
                aria-hidden="true"
                data-testid="sheet-grab"
                ref={grabRef}
              >
                <span className="sheet-grabber" />
              </div>
              {}
              <SheetTitle asChild>
                <h2>{step === "task" ? "New task" : `Model — ${agentLabel(agent)}`}</h2>
              </SheetTitle>

          {step === "model" ? (
            <div className="model-page" data-testid="new-task-model-page">
              <ModelPicker
                agent={agent}
                agentLabel={agentLabel(agent)}
                value={model}
                onChange={setModel}
                onCatalog={(catalog) =>
                  setModel(
                    (current) =>
                      current ||
                      readPref(`${LAST_MODEL_KEY_PREFIX}${agent}`) ||
                      catalog.default,
                  )
                }
              />
            </div>
          ) : (
            <>
          <label htmlFor="new-task-repo">Repository</label>
          {repos.length ? (
            <select
              id="new-task-repo"
              value={repo}
              onChange={(e) => {
                setRepo(e.target.value);
                setError(null);
                setExistingConflict(null);
              }}
            >
              {repos.map((option) => (
                <option key={option.name} value={option.name}>
                  {option.name}
                </option>
              ))}
            </select>
          ) : (
            <select id="new-task-repo" disabled>
              <option value="">No repositories configured</option>
            </select>
          )}

          {orchestrationChat ? (
            <>
              <label htmlFor="new-task-message">Message</label>
              <textarea
                id="new-task-message"
                rows={3}
                placeholder="What should the agent do?"
                value={message}
                onChange={(e) => {
                  draftMessage = e.target.value;
                  setMessage(e.target.value);
                  setError(null);
                  setExistingConflict(null);
                }}
              />
            </>
          ) : null}

          <label htmlFor="new-task-title-input">Title</label>
          <input
            id="new-task-title-input"
            type="text"
            maxLength={80}
            enterKeyHint="go"
            placeholder={orchestrationChat ? titleFromMessage(message) || "Short title" : "Short title"}
            value={title}
            onChange={(e) => {
              draftTitle = e.target.value;
              setTitle(e.target.value);
              setError(null);
              setExistingConflict(null);
            }}
          />

          <span className="field-label" id="new-task-agent">
            Agent
          </span>
          <div className="agent-picker" role="radiogroup" aria-labelledby="new-task-agent">
            {AGENTS.map((option) => (
              <button
                key={option.value}
                type="button"
                className={`agent-option${agent === option.value ? " is-selected" : ""}`}
                role="radio"
                aria-checked={agent === option.value}
                tabIndex={agent === option.value ? 0 : -1}
                onClick={() => setAgent(option.value)}
                onKeyDown={(event) => {
                  const next = agentForArrowKey(agent, event.key);
                  if (!next) return;
                  event.preventDefault();
                  setAgent(next);
                  const index = AGENTS.findIndex((entry) => entry.value === next);
                  const group = event.currentTarget.parentElement;
                  group?.querySelectorAll<HTMLButtonElement>(".agent-option")[index]?.focus();
                }}
              >
                {option.label}
              </button>
            ))}
          </div>

            </>
          )}

          {existingConflict ? (
            <div className="sheet-error" data-testid="new-task-existing-conflict">
              <p>
                {existingConflict.failed
                  ? "An earlier attempt to start this task failed. Open it to see why, or drop it and try again."
                  : "A task with this name already exists."}
              </p>
              <Button
                type="button"
                variant="secondary"
                data-testid="new-task-open-existing"
                onClick={() => {
                  onOpenTask?.(existingConflict.handle);
                  onClose?.();
                }}
              >
                Open task
              </Button>
            </div>
          ) : error ? (
            <p className="sheet-error">{error}</p>
          ) : null}

          <div className="sheet-actions">
            <Button
              type="button"
              variant="secondary"
              onClick={() => {
                if (step === "model") {
                  if (cardRef.current) cardRef.current.style.minHeight = "";
                  setStep("task");
                } else requestClose();
              }}
            >
              {step === "model" ? "Back" : "Cancel"}
            </Button>
            <Button type="submit" variant="default" disabled={submitting}>
              {submitting ? "Starting…" : step === "model" ? "Start" : "Next"}
            </Button>
            </div>
          </form>
        </div>
        </SheetContent>
      </Sheet>
    </FullscreenLayer>
  );
}
