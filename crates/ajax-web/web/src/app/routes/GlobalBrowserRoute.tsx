import { ChatSurface } from "@/features/chat/public";
import { GlobalBrowserView } from "@/features/browser/public";

interface GlobalBrowserRouteProps {
  outletClassName?: string;
  onBack: () => void;
}

export default function GlobalBrowserRoute({ outletClassName, onBack }: GlobalBrowserRouteProps) {
  return (
    <section className={outletClassName || undefined} data-outlet="global-browser" data-testid="outlet-global-browser">
      <GlobalBrowserView
        onBack={onBack}
        renderChat={(handle, onBusyChange, initialPrompt, onInitialPromptSent) => (
          <ChatSurface
            handle={handle}
            detail={null}
            detailStatus="ready"
            onSessionActivity={({ busy }) => onBusyChange(busy)}
            initialPrompt={initialPrompt}
            onInitialPromptSent={onInitialPromptSent}
          />
        )}
      />
    </section>
  );
}
