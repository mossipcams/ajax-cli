import { useEffect, useRef, useState, type FocusEvent, type FormEvent, type ReactNode } from "react";
import { agentLabel, useSessionModelsQuery } from "@/features/task/public";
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
import BrowserAskPanel from "./BrowserAskPanel";

const CHAT_AGENT_KEY = "ajax.browserChat.agent";

function storedChatValue(key: string): string {
  try {
    return localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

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
  renderChat?: (
    handle: string,
    onBusyChange: (busy: boolean) => void,
    initialPrompt: string | undefined,
    onInitialPromptSent: () => void,
  ) => ReactNode;
}

export default function GlobalBrowserView({ onBack, renderChat }: GlobalBrowserViewProps) {
  const [tabs, setTabs] = useState<BrowserTabInfo[]>([]);
  const [askOpen, setAskOpen] = useState(false);
  const [chatStarted, setChatStarted] = useState(false);
  const [pendingPrompt, setPendingPrompt] = useState<string | undefined>();
  const [chatAgent, setChatAgent] = useState<string>(() => storedChatValue(CHAT_AGENT_KEY) || "claude");
  const [chatModel, setChatModel] = useState<string>(() => {
    const agent = storedChatValue(CHAT_AGENT_KEY) || "claude";
    return storedChatValue(`ajax.browserChat.model.${agent}`);
  });
  const [allTabs, setAllTabs] = useState<BrowserAllTabInfo[]>([]);
  const [status, setStatus] = useState<BrowserConnectionStatus>("connecting");
  const [lockHolder, setLockHolder] = useState<BrowserLockHolder>({ kind: "agent" });
  const [agentBusy, setAgentBusy] = useState(false);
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

  const { data: modelCatalog } = useSessionModelsQuery(chatAgent);
  const modelLabel =
    modelCatalog?.models.find((entry) => entry.id === chatModel)?.label ?? (chatModel || "Default");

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
      agentBusy ||
      autoTakeAttemptedRef.current
    ) {
      return;
    }
    autoTakeAttemptedRef.current = true;
    controlRef.current?.take();
  }, [lockHolder, status, agentBusy]);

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

  const onPickAgent = (nextAgent: string) => {
    if (nextAgent === chatAgent) return;
    setChatAgent(nextAgent);
    setChatModel(storedChatValue(`ajax.browserChat.model.${nextAgent}`));
  };

  const onSend = (text: string) => {
    try {
      localStorage.setItem(CHAT_AGENT_KEY, chatAgent);
      localStorage.setItem(`ajax.browserChat.model.${chatAgent}`, chatModel);
    } catch (error) {
      void error;
    }
    setChatStarted(true);
    setPendingPrompt(text);
  };

  const onSessionBusy = (busy: boolean) => {
    setAgentBusy(busy);
    if (busy) {
      autoTakeAttemptedRef.current = false;
      if (driving) controlRef.current?.release();
    }
  };

  return (
    <div className={`browser-workspace task-detail global-browser${askOpen ? " browser-chat-open" : ""}`} data-testid="global-browser-view">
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
        onAskAgent={() => setAskOpen((open) => !open)}
      />
      {askOpen ? (
        chatStarted ? (
          <section className="browser-chat" data-testid="browser-chat">
<div
              className="browser-chat-head"
              data-testid="browser-chat-head"
            >
              <span>
                {agentLabel(chatAgent)} · {modelLabel}
              </span>
<button type="button" className="browser-toolbar-btn" data-testid="browser-chat-change" onClick={() => {
                setChatStarted(false);
                setPendingPrompt(undefined);
              }}>
                New chat
              </button>
            </div>
            {renderChat?.("@browser:" + chatAgent, onSessionBusy, pendingPrompt, () => setPendingPrompt(undefined))}
          </section>
        ) : (
<section className="browser-chat" data-testid="browser-ask-region">
<BrowserAskPanel agent={chatAgent} model={chatModel} onAgentChange={onPickAgent} onModelChange={setChatModel} onSend={onSend} />
          </section>
        )
      ) : null}
    </div>
  );
}
