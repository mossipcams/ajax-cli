import { useEffect, useRef, type ReactNode } from "react";
import type { Route } from "@/shared/lib/routes";
import { usePageCrossSlide } from "@/shared/hooks/useSwipePageTransition";
import { readRouteScrollOffset } from "../RouteScroll";

export default function PageStackBelow({
  route,
  chrome,
  nav,
  pushing = false,
  onPushEnd,
  children,
}: {
  route: Route | null;
  chrome?: ReactNode;
  nav?: ReactNode;
  pushing?: boolean;
  onPushEnd?: () => void;
  children: ReactNode;
}) {
  const crossSlide = usePageCrossSlide();
  const belowElRef = crossSlide?.belowElRef ?? null;
  const elRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const el = elRef.current;
    if (!el || !pushing) return;
    const onEnd = (event: Event) => {
      if (event.target === el) onPushEnd?.();
    };
    el.addEventListener("animationend", onEnd);
    return () => el.removeEventListener("animationend", onEnd);
  }, [pushing, onPushEnd]);

  if (!route) return null;

  const ref = (el: HTMLDivElement | null) => {
    elRef.current = el;
    if (belowElRef) belowElRef.current = el;
  };

  return (
    <div
      ref={ref}
      className={pushing ? "page-stack-below is-push" : "page-stack-below"}
      data-testid="page-stack-below"
      inert
      aria-hidden="true"
    >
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
