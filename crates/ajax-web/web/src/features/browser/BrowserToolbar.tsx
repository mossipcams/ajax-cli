import { type FocusEvent, type FormEvent, type ReactNode, type RefObject } from "react";
import type { BrowserAllTabInfo, BrowserConnection, BrowserTabInfo } from "./browserConnection";
import { GLOBAL_BROWSER_HANDLE } from "./browserConnection";
import type { BrowserConnectionStatus, BrowserLockHolder } from "./BrowserPane";

function browserTabLabel(tab: Pick<BrowserTabInfo, "title" | "url">): string {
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

interface BrowserToolbarBaseProps {
  controlRef: RefObject<BrowserConnection | null>;
  keyboardInputRef: RefObject<HTMLInputElement | null>;
  driving: boolean;
  onDone: () => void;
}

interface BrowserToolbarGlobalProps extends BrowserToolbarBaseProps {
  variant: "global";
  addressDraft: string;
  addressInputRef: RefObject<HTMLInputElement | null>;
  onAddressChange: (value: string) => void;
  onAddressFocus: (event: FocusEvent<HTMLInputElement>) => void;
  onAddressBlur: () => void;
  onAddressSubmit: (event: FormEvent<HTMLFormElement>) => void;
  activeHost: string | null;
  activeTitle: string;
  otherDrivingHandle: string | null;
  errorMessage: string;
  allTabs: BrowserAllTabInfo[];
  activeGlobalTabId: string;
  onAllTabSelect: (tabId: string) => void;
  onAskAgent?: () => void;
}

interface BrowserToolbarTaskProps extends BrowserToolbarBaseProps {
  variant: "task";
  stripLabel: string;
  dotClass: string;
  agentDriving: boolean;
  tabs: BrowserTabInfo[];
  activeTabId: string;
  onOpenDetails?: () => void;
  detailsOpen?: boolean;
  detailsPanelId?: string;
  chatOpen?: boolean;
  onToggleChat?: () => void;
}

type BrowserToolbarProps = BrowserToolbarGlobalProps | BrowserToolbarTaskProps;

function ownerLabel(owner: string): string {
  return owner === GLOBAL_BROWSER_HANDLE ? "Global" : owner;
}

function allTabOptionLabel(tab: BrowserAllTabInfo): string {
  return `${browserTabLabel(tab)} · ${ownerLabel(tab.owner)}`;
}

function ToolbarActions({
  driving,
  controlRef,
  keyboardInputRef,
  onDone,
  tabCount,
  tabSelect,
  chatOpen,
  onToggleChat,
  onAskAgent,
}: {
  driving: boolean;
  controlRef: RefObject<BrowserConnection | null>;
  keyboardInputRef: RefObject<HTMLInputElement | null>;
  onDone: () => void;
  tabCount: number;
  tabSelect: ReactNode;
  chatOpen?: boolean;
  onToggleChat?: () => void;
  onAskAgent?: () => void;
}) {
  return (
    <div className="browser-toolbar-actions" role="toolbar" aria-label="Browser controls">
      <button
        type="button"
        className="browser-toolbar-btn"
        data-testid="browser-done"
        aria-label="Done"
        onClick={onDone}
      >
        Done
      </button>
      <button
        type="button"
        className={`browser-toolbar-btn browser-toolbar-icon${driving ? "" : " is-disabled"}`}
        data-testid="browser-back"
        aria-label="Back"
        disabled={!driving}
        onClick={() => controlRef.current?.history("back")}
      >
        ‹
      </button>
      <button
        type="button"
        className={`browser-toolbar-btn browser-toolbar-icon${driving ? "" : " is-disabled"}`}
        data-testid="browser-forward"
        aria-label="Forward"
        disabled={!driving}
        onClick={() => controlRef.current?.history("forward")}
      >
        ›
      </button>
      <button
        type="button"
        className={`browser-toolbar-btn browser-toolbar-icon${driving ? "" : " is-disabled"}`}
        data-testid="browser-reload"
        aria-label="Reload"
        disabled={!driving}
        onClick={() => controlRef.current?.history("reload")}
      >
        ↻
      </button>
      <button
        type="button"
        className={`browser-toolbar-btn browser-toolbar-icon${driving ? "" : " is-disabled"}`}
        data-testid="browser-keyboard"
        aria-label="Keyboard"
        disabled={!driving}
        onClick={() => keyboardInputRef.current?.focus()}
      >
        ⌨
      </button>
      {onToggleChat ? (
        <button
          type="button"
          className="browser-toolbar-btn"
          data-testid="browser-chat-toggle"
          aria-label="Chat"
          aria-pressed={chatOpen === true}
          onClick={onToggleChat}
        >
          Chat
        </button>
      ) : null}
      {onAskAgent ? (
        <button
          type="button"
          className="browser-toolbar-btn"
          data-testid="browser-ask-agent"
          aria-label="Ask agent"
          onClick={onAskAgent}
        >
          Ask
        </button>
      ) : null}
      {tabCount > 0 ? (
        <div className="browser-tabs-picker">
          <span className="browser-tabs-count" aria-hidden="true">
            {tabCount}
          </span>
          {tabSelect}
        </div>
      ) : null}
    </div>
  );
}

export default function BrowserToolbar(props: BrowserToolbarProps) {
  const { controlRef, keyboardInputRef, driving, onDone } = props;

  if (props.variant === "global") {
    const {
      addressDraft,
      addressInputRef,
      onAddressChange,
      onAddressFocus,
      onAddressBlur,
      onAddressSubmit,
      activeHost,
      activeTitle,
      otherDrivingHandle,
      errorMessage,
      allTabs,
      activeGlobalTabId,
      onAllTabSelect,
      onAskAgent,
    } = props;
    const addressDisabled = otherDrivingHandle != null;
    const displayTitle = activeTitle.trim() || (activeHost ?? "");
    const tabCount = allTabs.length;

    return (
      <section
        className="browser-toolbar"
        data-testid="browser-interact-strip"
        aria-live="polite"
      >
        {errorMessage ? (
          <p className="browser-error" data-testid="browser-error" role="status">
            {errorMessage}
          </p>
        ) : null}
        <div className="browser-toolbar-row browser-toolbar-row-primary">
          <form
            className="browser-address-form"
            data-testid="browser-address-form"
            noValidate
            onSubmit={onAddressSubmit}
          >
            <div className="browser-address-field">
              <input
                ref={addressInputRef}
                type="text"
                inputMode="url"
                enterKeyHint="go"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                className="browser-address-input"
                data-testid="browser-address"
                value={addressDraft}
                disabled={addressDisabled}
                placeholder={addressDisabled ? `${otherDrivingHandle} is driving` : undefined}
                onChange={(event) => onAddressChange(event.target.value)}
                onInput={(event) => onAddressChange(event.currentTarget.value)}
                onFocus={onAddressFocus}
                onBlur={onAddressBlur}
              />
              {activeHost && !addressDisabled ? (
                <button
                  type="button"
                  className="browser-address-display"
                  tabIndex={-1}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => addressInputRef.current?.focus()}
                >
                  <span className="browser-address-host">{activeHost}</span>
                  {displayTitle !== activeHost ? (
                    <span className="browser-address-title">{displayTitle}</span>
                  ) : null}
                </button>
              ) : null}
            </div>
          </form>
          {addressDisabled ? (
            <button
              type="button"
              className="browser-toolbar-primary"
              data-testid="browser-take-over"
              onClick={() => controlRef.current?.take()}
            >
              Take over
            </button>
          ) : null}
        </div>
        <ToolbarActions
          driving={driving}
          controlRef={controlRef}
          keyboardInputRef={keyboardInputRef}
          onDone={onDone}
          tabCount={tabCount}
          onAskAgent={onAskAgent}
          tabSelect={
            allTabs.length > 1 ? (
              <select
                className="browser-all-tabs"
                data-testid="browser-all-tabs"
                value={activeGlobalTabId}
                onChange={(event) => onAllTabSelect(event.target.value)}
                aria-label="All browser tabs"
              >
                {allTabs.map((tab) => (
                  <option key={`${tab.owner}-${tab.id}`} value={tab.id}>
                    {allTabOptionLabel(tab)}
                  </option>
                ))}
              </select>
            ) : null
          }
        />
      </section>
    );
  }

  const {
    stripLabel,
    dotClass,
    agentDriving,
    tabs,
    activeTabId,
    onOpenDetails,
    detailsOpen = false,
    detailsPanelId,
    chatOpen,
    onToggleChat,
  } = props;

  return (
    <section
      className="browser-toolbar"
      data-testid="browser-interact-strip"
      aria-live="polite"
    >
      {agentDriving ? (
        <span className="browser-live-line" data-testid="browser-live-line" aria-hidden="true" />
      ) : null}
      <div className="browser-toolbar-row browser-toolbar-row-primary">
        <span className={dotClass} data-testid="browser-strip-dot" aria-hidden="true" />
        <span className="browser-toolbar-status" data-testid="browser-strip-label">
          {stripLabel}
        </span>
        <div className="browser-toolbar-row-actions">
          {driving ? (
            <button
              type="button"
              className="browser-toolbar-outlined"
              data-testid="browser-release"
              onClick={() => controlRef.current?.release()}
            >
              Release
            </button>
          ) : (
            <button
              type="button"
              className="browser-toolbar-primary"
              data-testid="browser-take-over"
              onClick={() => controlRef.current?.take()}
            >
              Take over
            </button>
          )}
          {onOpenDetails ? (
            <button
              type="button"
              className="browser-toolbar-btn browser-toolbar-icon"
              data-testid="task-meta-details-trigger"
              aria-label="Task details"
              aria-expanded={detailsOpen}
              {...(detailsPanelId ? { "aria-controls": detailsPanelId } : {})}
              onClick={onOpenDetails}
            >
              ⋯
            </button>
          ) : null}
        </div>
      </div>
      <ToolbarActions
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={onDone}
        tabCount={tabs.length}
        chatOpen={chatOpen}
        onToggleChat={onToggleChat}
        tabSelect={
          tabs.length > 1 ? (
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
          ) : null
        }
      />
    </section>
  );
}