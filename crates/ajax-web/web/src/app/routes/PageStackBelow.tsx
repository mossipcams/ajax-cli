import type { ReactNode } from "react";
import type { Route } from "@/shared/lib/routes";
import { usePageCrossSlide } from "@/shared/hooks/useSwipePageTransition";
import { readRouteScrollOffset } from "../RouteScroll";

export default function PageStackBelow({
  route,
  chrome,
  nav,
  children,
}: {
  route: Route | null;
  chrome?: ReactNode;
  nav?: ReactNode;
  children: ReactNode;
}) {
  const crossSlide = usePageCrossSlide();
  const belowElRef = crossSlide?.belowElRef ?? null;
  if (!route) return null;

  const ref = belowElRef
    ? (el: HTMLElement | null) => {
        belowElRef.current = el;
      }
    : undefined;

  return (
    <div ref={ref} className="page-stack-below" data-testid="page-stack-below" inert aria-hidden="true">
      <div className="page-stack-below-scrim" data-testid="page-stack-below-scrim" aria-hidden="true" />
      {chrome}
      <div className="page-stack-below-content">
        <div
          className="page-stack-below-scroll"
          style={{ transform: `translate3d(0, ${-readRouteScrollOffset(route)}px, 0)` }}
        >
          {children}
        </div>
      </div>
      {nav}
    </div>
  );
}
