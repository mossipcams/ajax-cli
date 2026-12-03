import { useEffect, useRef, useState, type FormEvent, type FocusEvent } from "react";
import { Button } from "@/shared/ui/button";
import { taskBrowserHash } from "@/shared/lib/routes";
import BrowserPane, {
  type BrowserConnectionStatus,
  type BrowserLockHolder,
  type BrowserTabInfo,
} from "./BrowserPane";
import BrowserInteractStrip, { browserStripState, browserTabLabel } from "./BrowserInteractStrip";
import {
  GLOBAL_BROWSER_HANDLE,
  normalizeNavigateUrl,
  type BrowserAllTabInfo,
  type BrowserConnection,
} from "./browserConnection";

function capitalize(word: string): string {
  if (!word) return word;
  return word.charAt(0).toUpperCase() + word.slice(1);
}

function activeTabUrl(tabs: BrowserTabInfo[]): string {
  const active = tabs.find((tab) => tab.active) ?? tabs[0];
  return active?.url ?? "";
}

interface GlobalBrowserViewProps {
  onBack?: () => void;
}

function ownerLabel(owner: string): string {
  return owner === GLOBAL_BROWSER_HANDLE ? "Global" : owner;
}

function allTabOptionLabel(tab: BrowserAllTabInfo): string {
  return `${browserTabLabel(tab)} · ${ownerLabel(tab.owner)}`;
}

export default function GlobalBrowserView({ onBack }: GlobalBrowserViewProps) {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [allTabs, setAllTabs] = useState<BrowserAllTabInfo[]>([]);
  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const [lockHolder, setLockHolder] = useState<BrowserLockHolder>({ kind: "agent" });
  const [mode, setMode] = useState("headless");
  const [viewport, setViewport] = useState("mobile");
  const [addressDraft, setAddressDraft] = useState("");
  const [addressDirty, setAddressDirty] = useState(false);
  const [errorMessage, setErrorMessage] = useState("");
  const controlRef = useRef<BrowserConnection | null>(null);
  const keyboardInputRef = useRef<HTMLInputElement | null>(null);
  const addressInputRef = useRef<HTMLInputElement | null>(null);

  const { driving, stripLabel, dotClass } = browserStripState(
    lockHolder,
    GLOBAL_BROWSER_HANDLE,
    status,
    tabs,
    true,
  );

  const activeUrl = activeTabUrl(tabs);
  const activeGlobalTabId = tabs.find((tab) => tab.active)?.id ?? tabs[0]?.id ?? "";

  useEffect(() => {
    if (!addressDirty) setAddressDraft(activeUrl);
  }, [activeUrl, addressDirty]);

  const clearError = () => setErrorMessage("");

  const onAddressFocus = (event: FocusEvent<HTMLInputElement>) => {
    setAddressDirty(true);
    event.currentTarget.select();
  };

  const onAddressBlur = () => {
    setAddressDirty(false);
    setAddressDraft(activeUrl);
  };

  const onAddressSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const raw = (addressInputRef.current?.value ?? addressDraft).trim();
    const url = normalizeNavigateUrl(raw);
    if (!url) return;
    clearError();
    if (!driving) controlRef.current?.take();
    controlRef.current?.navigate(url);
    setAddressDirty(false);
    addressInputRef.current?.blur();
  };

  const onAllTabSelect = (tab: BrowserAllTabInfo) => {
    clearError();
    if (tab.owner === GLOBAL_BROWSER_HANDLE) {
      if (!driving) controlRef.current?.take();
      controlRef.current?.switchTab(tab.id);
      return;
    }
    window.location.hash = taskBrowserHash(tab.owner);
  };

  return (
    <div className="task-detail" data-testid="global-browser-view">
      <header className="detail-header">
        <button type="button" className="back" onClick={() => onBack?.()}>
          ← Back
        </button>
        <div className="detail-title-stack">
          <h1 className="detail-title">Browser</h1>
          <p className="browser-mode-line" data-testid="browser-mode-line">
            {capitalize(mode)} · {capitalize(viewport)}
          </p>
        </div>
        {allTabs.length > 1 ? (
          <select
            className="browser-all-tabs"
            data-testid="browser-all-tabs"
            value={activeGlobalTabId}
            onChange={(event) => {
              const tab = allTabs.find((item) => item.id === event.target.value);
              if (tab) onAllTabSelect(tab);
            }}
            aria-label="All browser tabs"
          >
            {allTabs.map((tab) => (
              <option key={`${tab.owner}-${tab.id}`} value={tab.id}>
                {allTabOptionLabel(tab)}
              </option>
            ))}
          </select>
        ) : null}
      </header>

      <form className="browser-address-form" onSubmit={onAddressSubmit}>
        <input
          ref={addressInputRef}
          type="text"
          className="browser-address-input"
          data-testid="browser-address"
          value={addressDraft}
          placeholder="Enter URL"
          onChange={(event) => {
            setAddressDraft(event.target.value);
            setAddressDirty(true);
          }}
          onInput={(event) => {
            setAddressDraft(event.currentTarget.value);
            setAddressDirty(true);
          }}
          onFocus={onAddressFocus}
          onBlur={onAddressBlur}
        />
        <Button
          type="submit"
          variant="secondary"
          className="browser-address-go"
          data-testid="browser-address-go"
        >
          Go
        </Button>
      </form>

      {errorMessage ? (
        <p className="browser-error" data-testid="browser-error" role="status">
          {errorMessage}
        </p>
      ) : null}

      <section>
        <BrowserPane
          handle={GLOBAL_BROWSER_HANDLE}
          onTabsChange={(next) => {
            setTabs(next);
            clearError();
          }}
          onStatusChange={setStatus}
          onLockChange={setLockHolder}
          onModeChange={(nextMode, nextViewport) => {
            setMode(nextMode);
            setViewport(nextViewport);
          }}
          onAllTabsChange={setAllTabs}
          onError={setErrorMessage}
          controlRef={controlRef}
          keyboardInputRef={keyboardInputRef}
          driving={driving}
          emptyTitle="No page open"
          emptyHint="Enter an address above."
        />
      </section>

      <BrowserInteractStrip
        stripLabel={stripLabel}
        dotClass={dotClass}
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
      />
    </div>
  );
}