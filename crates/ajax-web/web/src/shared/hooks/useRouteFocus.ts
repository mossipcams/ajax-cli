import { useEffect, useRef } from "react";
import type { Route } from "@/shared/lib/routes";

function focusRoute(route: Route): void {
  const outlet = document.querySelector<HTMLElement>(`[data-outlet="${route.kind}"]`);
  if (!outlet || outlet.contains(document.activeElement)) return;
  outlet.tabIndex = -1;
  outlet.focus({ preventScroll: true });
}

export function useRouteFocus(route: Route, transitioning: boolean): void {
  const seenRef = useRef<Route | null>(null);
  const pendingRef = useRef(false);

  useEffect(() => {
    if (seenRef.current !== route) {
      if (seenRef.current) pendingRef.current = true;
      seenRef.current = route;
    }
    if (transitioning || !pendingRef.current) return;
    pendingRef.current = false;
    focusRoute(route);
  }, [route, transitioning]);
}
