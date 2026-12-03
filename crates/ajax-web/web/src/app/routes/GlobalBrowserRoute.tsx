import { GlobalBrowserView } from "@/features/browser/public";

interface GlobalBrowserRouteProps {
  outletClassName?: string;
  onBack: () => void;
}

export default function GlobalBrowserRoute({ outletClassName, onBack }: GlobalBrowserRouteProps) {
  return (
    <section
      className={outletClassName || undefined}
      data-outlet="global-browser"
      data-testid="outlet-global-browser"
    >
      <GlobalBrowserView onBack={onBack} />
    </section>
  );
}