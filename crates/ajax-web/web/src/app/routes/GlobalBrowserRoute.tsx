import { GlobalBrowserView } from "@/features/browser/public";
import type { BrowserCockpitView, RepoSummary } from "@/shared/lib/types";

interface GlobalBrowserRouteProps {
  outletClassName?: string;
  onBack: () => void;
  repos: RepoSummary[];
  onCockpit?: (cockpit: BrowserCockpitView) => void;
}

export default function GlobalBrowserRoute({
  outletClassName,
  onBack,
  repos,
  onCockpit,
}: GlobalBrowserRouteProps) {
  return (
    <section
      className={outletClassName || undefined}
      data-outlet="global-browser"
      data-testid="outlet-global-browser"
    >
      <GlobalBrowserView onBack={onBack} repos={repos} onCockpit={onCockpit} />
    </section>
  );
}