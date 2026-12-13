import type {
  BrowserCockpitDelegate,
  BrowserTaskCard,
  CockpitDelegateState,
} from "@/shared/lib/types";

interface CockpitDelegatePresentation {
  tone: string;
  stateLabel: "Running" | "Waiting" | "Failed" | "Done" | "Cancelled";
}

const PRESENTATION: Record<CockpitDelegateState, CockpitDelegatePresentation> = {
  running: { tone: "running", stateLabel: "Running" },
  queued: { tone: "waiting", stateLabel: "Waiting" },
  failed: { tone: "error", stateLabel: "Failed" },
  completed: { tone: "done", stateLabel: "Done" },
  cancelled: { tone: "muted", stateLabel: "Cancelled" },
};

export function cockpitDelegatePresentation(
  state: CockpitDelegateState,
): CockpitDelegatePresentation {
  return PRESENTATION[state];
}

export function cockpitDelegateLabel(delegate: Pick<BrowserCockpitDelegate, "label">): string {
  const trimmed = delegate.label.trim();
  return trimmed || "Delegated run";
}

export function cockpitDelegatesForCard(
  card: Pick<BrowserTaskCard, "delegates">,
): BrowserCockpitDelegate[] {
  return card.delegates ?? [];
}