import { useEffect, useRef, useState, type FocusEvent, type FormEvent } from "react";
import type { BrowserCockpitView, RepoSummary } from "@/shared/lib/types";
import { NewTaskSheet } from "@/features/task/public";
import { taskBrowserHash } from "@/shared/lib/routes";
import BrowserPane, {
  type BrowserConnectionStatus,
  type BrowserLockHolder,
  type BrowserTabInfo,
} from "./BrowserPane";
import BrowserToolbar, { browserStripState } from "./BrowserToolbar";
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

function activeTabTitle(tabs: BrowserTabInfo[]): string {
  const active = tabs.find((tab) => tab.active) ?? tabs[0];
  return active?.title?.trim() ?? "";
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

interface GlobalBrowserViewProps {
  onBack?: () => void;
  repos: RepoSummary[];
  onCockpit?: (cockpit: BrowserCockpitView) => void;
}

export default function GlobalBrowserView({ onBack, repos, onCockpit }: GlobalBrowserViewProps) {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [askSheetOpen, setAskSheetOpen] = useState(false);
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
  const autoTakeAttemptedRef = useRef(false);
  const lockFromSocketRef = useRef(false);
  const prevActiveUrlRef = useRef("");

  const { driving } = browserStripState(lockHolder, GLOBAL_BROWSER_HANDLE, status, tabs, true);

  const activeUrl = activeTabUrl(tabs);
  const activeGlobalTabId = tabs.find((tab) => tab.active)?.id ?? tabs[0]?.id ?? "";
  const otherDrivingHandle =
    lockHolder.kind === "user" && lockHolder.handle !== GLOBAL_BROWSER_HANDLE
      ? lockHolder.handle
      : null;

  useEffect(() => {
    if (!addressDirty) setAddressDraft(activeUrl);
  }, [activeUrl, addressDirty]);

  useEffect(() => {
    if (
      !lockFromSocketRef.current ||
      status !== "connected" ||
      lockHolder.kind !== "agent" ||
      autoTakeAttemptedRef.current
    ) {
      return;
    }
    autoTakeAttemptedRef.current = true;
    controlRef.current?.take();
  }, [lockHolder, status]);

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

  const onAllTabSelect = (tabId: string) => {
    const tab = allTabs.find((item) => item.id === tabId);
    if (!tab) return;
    clearError();
    if (tab.owner === GLOBAL_BROWSER_HANDLE) {
      if (!driving) controlRef.current?.take();
      controlRef.current?.switchTab(tab.id);
      return;
    }
    window.location.hash = taskBrowserHash(tab.owner);
  };

  return (
    <div className="browser-workspace task-detail global-browser" data-testid="global-browser-view">
      <div className="browser-safe-top" aria-hidden="true" />
      <section className="browser-pane-host">
        <BrowserPane
          handle={GLOBAL_BROWSER_HANDLE}
          onTabsChange={(next) => {
            setTabs(next);
            const nextUrl = activeTabUrl(next);
            if (nextUrl && nextUrl !== prevActiveUrlRef.current) {
              prevActiveUrlRef.current = nextUrl;
              clearError();
            }
          }}
          onStatusChange={setStatus}
          onLockChange={(holder) => {
            lockFromSocketRef.current = true;
            setLockHolder(holder);
          }}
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
          emptyHint="Enter an address below."
        />
        {tabs.length === 0 ? (
          <p className="browser-mode-line browser-empty-mode" data-testid="browser-mode-line">
            {capitalize(mode)} · {capitalize(viewport)}
          </p>
        ) : null}
      </section>
      <BrowserToolbar
        variant="global"
        driving={driving}
        controlRef={controlRef}
        keyboardInputRef={keyboardInputRef}
        onDone={() => onBack?.()}
        addressDraft={addressDraft}
        addressInputRef={addressInputRef}
        onAddressChange={setAddressDraft}
        onAddressFocus={onAddressFocus}
        onAddressBlur={onAddressBlur}
        onAddressSubmit={onAddressSubmit}
        activeHost={activeTabHost(tabs)}
        activeTitle={activeTabTitle(tabs)}
        otherDrivingHandle={otherDrivingHandle}
        errorMessage={errorMessage}
        allTabs={allTabs}
        activeGlobalTabId={activeGlobalTabId}
        onAllTabSelect={onAllTabSelect}
        onAskAgent={() => setAskSheetOpen(true)}
      />
      {askSheetOpen ? (
        <NewTaskSheet
          repos={repos}
          onClose={() => setAskSheetOpen(false)}
          onCockpit={onCockpit}
          onOpenTask={(handle, latestCockpit) => {
            if (latestCockpit) onCockpit?.(latestCockpit);
            setAskSheetOpen(false);
            window.location.hash = taskBrowserHash(handle);
          }}
        />
      ) : null}
    </div>
  );
}
