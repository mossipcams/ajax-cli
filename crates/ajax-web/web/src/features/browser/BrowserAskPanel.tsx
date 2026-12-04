import { useEffect, useState } from "react";
import { AGENTS, agentLabel, ModelPicker, useSessionModelsQuery } from "@/features/task/public";

interface Props {
  agent: string;
  model: string;
  onAgentChange(agent: string): void;
  onModelChange(model: string): void;
  onSend(text: string): void;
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

export default function BrowserAskPanel({ agent, model, onAgentChange, onModelChange, onSend }: Props) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const Label = agentLabel(agent);
  const { data: catalog } = useSessionModelsQuery(agent);

  useEffect(() => {
    if (catalog && !model) onModelChange(catalog.default);
  }, [agent, catalog, model, onModelChange]);

  const modelLabel = catalog?.models.find((entry) => entry.id === model)?.label ?? (model || "Default");

  function submit(event: { preventDefault(): void }) {
    event.preventDefault();
    const text = draft.trim();
    if (!text) return;
    onSend(text);
    setDraft("");
  }

  return (
    <section className="browser-ask" data-testid="browser-ask-panel">
      <div className="browser-ask-head">
        <div className="browser-ask-tabs" role="radiogroup" aria-label="Harness">
          {AGENTS.map((option) => (
            <button
              key={option.value}
              type="button"
              className="browser-ask-tab"
              role="radio"
              aria-checked={agent === option.value}
              tabIndex={agent === option.value ? 0 : -1}
              onClick={() => onAgentChange(option.value)}
              onKeyDown={(event) => {
                const next = agentForArrowKey(agent, event.key);
                if (!next) return;
                event.preventDefault();
                onAgentChange(next);
                const index = AGENTS.findIndex((entry) => entry.value === next);
                event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>(".browser-ask-tab")[index]?.focus();
              }}
            >
              {option.label}
            </button>
          ))}
        </div>
        <button type="button" className="browser-ask-model" data-testid="browser-ask-model" aria-haspopup="dialog" aria-expanded={menuOpen} onClick={() => setMenuOpen((open) => !open)}>
          <span className="browser-ask-model-label">{modelLabel}</span>
          <span aria-hidden>▾</span>
        </button>
      </div>
      {menuOpen ? (
        <div className="browser-ask-menu" data-testid="browser-ask-menu" role="dialog" aria-label="Model">
          <div className="browser-ask-menu-head">
            <span className="browser-ask-menu-title">Model</span>
            <button type="button" data-testid="browser-ask-menu-done" onClick={() => setMenuOpen(false)}>
              Done
            </button>
          </div>
          <ModelPicker
            agent={agent}
            agentLabel={agentLabel(agent)}
            value={model}
            onChange={(selection) => {
              onModelChange(selection);
              setMenuOpen(false);
            }}
          />
        </div>
      ) : (
        <p className="browser-ask-hint">{Label} can see and drive this page. Ask it to search, fill a form or compare prices.</p>
      )}
      <form className="browser-ask-composer" onSubmit={submit}>
        <textarea
          data-testid="browser-ask-input"
          rows={1}
          placeholder={`Ask ${Label}…`}
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey) submit(event);
          }}
        />
        <button className="browser-ask-send" data-testid="browser-ask-send" type="submit" disabled={!draft.trim()} aria-label="Send">
          ↑
        </button>
      </form>
    </section>
  );
}
