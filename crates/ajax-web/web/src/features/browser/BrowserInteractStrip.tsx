import type { RefObject } from "react";
import { Button } from "@/shared/ui/button";
import type { BrowserConnection, BrowserTabInfo } from "./browserConnection";
import { GLOBAL_BROWSER_HANDLE } from "./browserConnection";
import type { BrowserConnectionStatus, BrowserLockHolder } from "./BrowserPane";

export function browserTabLabel(tab: Pick<BrowserTabInfo, "title" | "url">): string {
  if (tab.title?.trim()) return tab.title.trim();
  try {
    return new URL(tab.url).host;
  } catch {
    return tab.url;
  }
}

function activeTabHost(tabs: BrowserTabInfo[]): string | null {
  const active = tabs.find((tab) => tab.active) ?? tabs[0];
  if (!active?.url) return null;
  try {
    return new URL(active.url).host;
  } catch {
    return active.url;
  }
}

export function browserStripState(
  lockHolder: BrowserLockHolder,
  selfHandle: string,
  status: BrowserConnectionStatus,
  tabs: BrowserTabInfo[],
  isGlobalView = false,
): { driving: boolean; stripLabel: string; dotClass: string } {
  const driving = lockHolder.kind === "user" && lockHolder.handle === selfHandle;
  const otherDriving = lockHolder.kind === "user" && lockHolder.handle !== selfHandle;
  const agentDriving = lockHolder.kind === "agent";
  const liveDot = status === "connected" && tabs.length > 0 && (agentDriving || driving);
  const dotClass =
    driving || otherDriving || (isGlobalView && agentDriving)
      ? "status-dot tone-muted"
      : `status-dot tone-running${liveDot ? " is-live" : ""}`;

  const host = activeTabHost(tabs);
  let stripLabel: string;
  if (driving) {
    stripLabel = "You're driving";
  } else if (otherDriving) {
    stripLabel =
      lockHolder.handle === GLOBAL_BROWSER_HANDLE && selfHandle !== GLOBAL_BROWSER_HANDLE
        ? "Global browser in use"
        : `${lockHolder.handle} is driving`;
  } else if (isGlobalView && agentDriving) {
    stripLabel = "Not in use";
  } else {
    stripLabel = `Agent driving${host ? ` · ${host}` : ""}`;
  }

  return { driving, stripLabel, dotClass };
}

interface BrowserInteractStripProps {
  stripLabel: string;
  dotClass: string;
  driving: boolean;
  controlRef: RefObject<BrowserConnection | null>;
  keyboardInputRef: RefObject<HTMLInputElement | null>;
  tabs?: BrowserTabInfo[];
  activeTabId?: string;
}

export default function BrowserInteractStrip({
  stripLabel,
  dotClass,
  driving,
  controlRef,
  keyboardInputRef,
  tabs = [],
  activeTabId = "",
}: BrowserInteractStripProps) {
  return (
    <section
      className="browser-interact-strip"
      data-testid="browser-interact-strip"
      aria-live="polite"
    >
      <span className={dotClass} data-testid="browser-strip-dot" aria-hidden="true" />
      <span className="browser-interact-strip-label" data-testid="browser-strip-label">
        {stripLabel}
      </span>
      {tabs.length > 1 ? (
        <select
          className="browser-tab-select"
          data-testid="browser-tab-select"
          value={activeTabId}
          disabled={!driving}
          onChange={(event) => controlRef.current?.switchTab(event.target.value)}
          aria-label="Browser tab"
        >
          {tabs.map((tab) => (
            <option key={tab.id} value={tab.id}>
              {browserTabLabel(tab)}
            </option>
          ))}
        </select>
      ) : null}
      {driving ? (
        <Button
          type="button"
          variant="secondary"
          className="browser-strip-action"
          data-testid="browser-keyboard"
          onClick={() => keyboardInputRef.current?.focus()}
        >
          Keyboard
        </Button>
      ) : null}
      {driving ? (
        <Button
          type="button"
          variant="secondary"
          className="browser-strip-action"
          data-testid="browser-release"
          onClick={() => controlRef.current?.release()}
        >
          Release
        </Button>
      ) : (
        <Button
          type="button"
          variant="secondary"
          className="browser-strip-action"
          data-testid="browser-take-over"
          onClick={() => controlRef.current?.take()}
        >
          Take over
        </Button>
      )}
    </section>
  );
}