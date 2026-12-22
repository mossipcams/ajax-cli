import type { BrowserTaskCard, BrowserTaskCardGit, WebAction } from "@/shared/lib/types";

export type DropConfirmGit = {
  unpushed_commits?: number;
  dirty?: boolean;
} | null | undefined;

function dropRiskSentences(git: DropConfirmGit): string[] {
  if (!git) return [];
  const risks: string[] = [];
  const unpushed = git.unpushed_commits ?? 0;
  if (unpushed > 0) {
    risks.push(
      `${unpushed} unpushed commit${unpushed === 1 ? "" : "s"} will be deleted`,
    );
  }
  if (git.dirty) {
    risks.push("uncommitted changes will be deleted");
  }
  return risks;
}

export function dropConfirmGitFromCard(card: BrowserTaskCard): BrowserTaskCardGit | null {
  return card.git ?? null;
}

export function buildDropConfirmMessage(handle: string, git?: DropConfirmGit): string {
  const risks = dropRiskSentences(git);
  if (risks.length === 0) {
    return `Confirm Drop for ${handle}?`;
  }
  return `Drop ${handle}? ${risks.join("; ")}.`;
}

export function buildActionConfirmMessage(
  action: WebAction,
  handle: string,
  git?: DropConfirmGit,
): string {
  if (action.action === "drop") {
    return buildDropConfirmMessage(handle, git);
  }
  return `Confirm ${action.label} for ${handle}?`;
}