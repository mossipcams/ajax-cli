import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from "react";
import { useMobileKeyboard } from "@/shared/hooks/useMobileKeyboard";
import {
  claimSessionViewportOwnership,
  releaseSessionViewportOwnership,
  sessionSurfaceStyle,
} from "@/shared/lib/sessionViewport";
import { createChatScroll } from "./chatScroll";

interface HistoryScrollControl {
  hasEarlier: boolean;
  revealEarlier: () => number;
  windowGeneration: number;
}

interface ChatScrollerContextValue {
  surfaceStyle: CSSProperties | undefined;
  scrollToLatest: () => void;
  threadRef: RefObject<HTMLDivElement | null>;
  innerRef: RefObject<HTMLDivElement | null>;
  behind: boolean;
  hasEarlier: boolean;
  earlierError: boolean;
  loadEarlier: () => void;
}

const ChatScrollerContext = createContext<ChatScrollerContextValue | null>(null);

export function useChatScroller(): ChatScrollerContextValue {
  const value = useContext(ChatScrollerContext);
  if (!value) {
    throw new Error("useChatScroller must be used within ChatScroller");
  }
  return value;
}

interface Props {
  revision: number;
  sessionKey: string;
  activityCount?: number;
  historyScroll?: HistoryScrollControl;
  earlierError?: boolean;
  children: ReactNode;
}

export default function ChatScroller({
  revision,
  sessionKey,
  activityCount = 0,
  historyScroll,
  earlierError = false,
  children,
}: Props) {
  const threadRef = useRef<HTMLDivElement | null>(null);
  const innerRef = useRef<HTMLDivElement | null>(null);
  const [chatScroll] = useState(createChatScroll);
  const behind = !useSyncExternalStore(chatScroll.subscribe, chatScroll.atLatest);
  const { keyboardOpen, innerHeight, visualViewportHeight } = useMobileKeyboard();

  useEffect(() => {
    claimSessionViewportOwnership();
    return releaseSessionViewportOwnership;
  }, []);

  useLayoutEffect(() => {
    chatScroll.setHistory(
      historyScroll
        ? {
            hasEarlier: historyScroll.hasEarlier,
            loadEarlier: () => {
              historyScroll.revealEarlier();
            },
            generation: historyScroll.windowGeneration,
          }
        : null,
    );
  });

  useLayoutEffect(() => {
    const thread = threadRef.current;
    const inner = innerRef.current;
    if (!thread || !inner) return;
    return chatScroll.attach(thread, inner, sessionKey);
  }, [chatScroll, sessionKey]);

  useLayoutEffect(() => {
    chatScroll.setKeyboardOpen(keyboardOpen);
  }, [chatScroll, keyboardOpen]);

  useLayoutEffect(() => {
    chatScroll.settle();
  }, [chatScroll, revision, historyScroll?.windowGeneration]);

  const [seenSteps, setSeenSteps] = useState(activityCount);
  if (!behind && seenSteps !== activityCount) setSeenSteps(activityCount);
  const unseenSteps = behind ? Math.max(0, activityCount - seenSteps) : 0;

  const surfaceStyle = sessionSurfaceStyle(innerHeight, visualViewportHeight, keyboardOpen);
  const scrollToLatest = chatScroll.toLatest;
  const loadEarlier = () => {
    historyScroll?.revealEarlier();
  };
  const hasEarlier = historyScroll?.hasEarlier ?? false;

  return (
    <ChatScrollerContext.Provider
      value={{ surfaceStyle, scrollToLatest, threadRef, innerRef, behind, hasEarlier, earlierError, loadEarlier }}
    >
      {children}
      <ChatScrollJump unseenSteps={unseenSteps} />
    </ChatScrollerContext.Provider>
  );
}

export function ChatScrollThread({ children }: { children: ReactNode }) {
  const { threadRef, innerRef, hasEarlier, earlierError, loadEarlier } = useChatScroller();
  return (
    <div className="session-thread" ref={threadRef} data-testid="session-thread">
      <div className="session-thread-inner" ref={innerRef} data-testid="session-thread-inner" role="log" aria-label="Conversation">
        {hasEarlier ? (
          <button
            type="button"
            className="session-load-earlier"
            data-testid="session-load-earlier"
            onClick={() => loadEarlier()}
          >
            {earlierError ? "Couldn't load earlier messages — tap to retry" : "Load earlier"}
          </button>
        ) : null}
        {children}
      </div>
    </div>
  );
}

function ChatScrollJump({ unseenSteps = 0 }: { unseenSteps?: number }) {
  const { behind, scrollToLatest } = useChatScroller();
  if (!behind) return null;
  return (
    <button type="button" className="session-jump" data-testid="session-jump" onClick={scrollToLatest}>
      Jump to latest
      {unseenSteps ? ` · ${unseenSteps} new ${unseenSteps === 1 ? "step" : "steps"}` : ""}
    </button>
  );
}
