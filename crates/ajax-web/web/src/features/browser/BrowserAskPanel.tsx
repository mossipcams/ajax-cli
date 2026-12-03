import { AGENTS, agentLabel, ModelPicker } from "@/features/task/public";

interface Props {
  agent: string;
  model: string;
  onAgentChange(agent: string): void;
  onModelChange(model: string): void;
  onStart(): void;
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

export default function BrowserAskPanel({ agent, model, onAgentChange, onModelChange, onStart }: Props) {
  return (
    <section className="browser-ask" data-testid="browser-ask-panel">
      <h2 className="browser-ask-title" data-testid="browser-ask-title">
        Ask an agent
      </h2>
      <div className="agent-picker" role="radiogroup" aria-label="Harness">
        {AGENTS.map((option) => (
          <button
            key={option.value}
            type="button"
            className={`agent-option${agent === option.value ? " is-selected" : ""}`}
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
              const group = event.currentTarget.parentElement;
              group?.querySelectorAll<HTMLButtonElement>(".agent-option")[index]?.focus();
            }}
          >
            {option.label}
          </button>
        ))}
      </div>
      <ModelPicker
        agent={agent}
        agentLabel={agentLabel(agent)}
        value={model}
        onChange={onModelChange}
        onCatalog={(catalog) => {
          if (!model) onModelChange(catalog.default);
        }}
      />
      <button type="button" className="browser-ask-start" data-testid="browser-ask-start" disabled={!model} onClick={onStart}>
        Start chat
      </button>
    </section>
  );
}
