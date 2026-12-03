import { useRef, useState, type FormEvent } from "react";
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
  type BrowserAllTabInfo,
  type BrowserConnection,
} from "./browserConnection";

function capitalize(word: string): string {
  if (!word) return word;
  return word.charAt(0).toUpperCase() + word.slice(1);
}

function ownerLabel(owner: string): string {
  return owner === GLOBAL_BROWSER_HANDLE ? "Global" : owner;
}

function normalizeNavigateUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return trimmed;
  if (/^[a-zA-Z][a-zA-Z\d+\-.]*:/.test(trimmed)) return trimmed;
  return `https://${trimmed}`;
}

interface GlobalBrowserViewProps {
  onBack?: () => void;
}

export default function GlobalBrowserView({ onBack }: GlobalBrowserViewProps) {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [allTabs, setAllTabs] = useState<BrowserAllTabInfo[]>([]);
  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const [lockHolder, setLockHolder] = useState<BrowserLockHolder>({ kind: "agent" });
  const [mode, setMode] = useState("headless");
  const [viewport, setViewport] = useState("mobile");
  const [address, setAddress] = useState("");
  const controlRef = useRef<BrowserConnection | null>(null);
  const keyboardInputRef = useRef<HTMLInputElement | null>(null);

  const { driving, stripLabel, dotClass } = browserStripState(
    lockHolder,
    GLOBAL_BROWSER_HANDLE,
    status,
    tabs,
  );

  const onAddressSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const url = normalizeNavigateUrl(address);
    if (!url) return;
    controlRef.current?.navigate(url);
  };

  return (
    <div className="global-browser-view" data-testid="global-browser-view">
      <header className="global-browser-header detail-header">
        <div className="detail-header-controls">
          <Button
            type="button"
            variant="secondary"
            className="settings-back"
            onClick={() => onBack?.()}
          >
            Back
          </Button>
        </div>
        <h2 className="global-browser-title">Browser</h2>
      </header>

      <p className="browser-mode-line" data-testid="browser-mode-line">
        {capitalize(mode)} · {capitalize(viewport)}
      </p>

      <form className="browser-address-form" onSubmit={onAddressSubmit}>
        <input
          type="text"
          className="browser-address-input"
          data-testid="browser-address"
          value={address}
          disabled={!driving}
          placeholder="Enter URL"
          onChange={(event) => setAddress(event.target.value)}
        />
        <Button
          type="submit"
          variant="secondary"
          className="browser-address-go"
          data-testid="browser-address-go"
          disabled={!driving}
        >
          Go
        </Button>
      </form>

      <section>
        <BrowserPane
          handle={GLOBAL_BROWSER_HANDLE}
          onTabsChange={setTabs}
          onStatusChange={setStatus}
          onLockChange={setLockHolder}
          onModeChange={(nextMode, nextViewport) => {
            setMode(nextMode);
            setViewport(nextViewport);
          }}
          onAllTabsChange={setAllTabs}
          controlRef={controlRef}
          keyboardInputRef={keyboardInputRef}
          driving={driving}
        />
      </section>

      <BrowserInteractStrip
        stripLabel={stripLabel}
        dotClass={dotClass}
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
      />

      <ul className="browser-all-tabs" data-testid="browser-all-tabs">
        {allTabs.map((tab) => {
          const label = browserTabLabel(tab);
          const owner = ownerLabel(tab.owner);
          if (tab.owner === GLOBAL_BROWSER_HANDLE) {
            return (
              <li key={tab.id} className="browser-all-tabs-item">
                <button
                  type="button"
                  className="browser-all-tabs-global"
                  disabled={!driving}
                  onClick={() => controlRef.current?.switchTab(tab.id)}
                >
                  <span className="browser-all-tabs-label">{label}</span>
                  <span className="browser-all-tabs-owner">{owner}</span>
                </button>
              </li>
            );
          }
          return (
            <li key={tab.id} className="browser-all-tabs-item">
              <a className="browser-all-tabs-task" href={taskBrowserHash(tab.owner)}>
                <span className="browser-all-tabs-label">{label}</span>
                <span className="browser-all-tabs-owner">{owner}</span>
              </a>
            </li>
          );
        })}
      </ul>
    </div>
  );
}