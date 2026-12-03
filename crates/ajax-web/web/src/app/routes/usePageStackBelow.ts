import { createElement, type ReactNode, type RefObject } from "react";
import { parseRoute, sessionHash, type Route } from "@/shared/lib/routes";
import { detailSessionCapable, resolveTaskWorkspaceHash } from "@/features/task-workspace/public";
import { isTaskStackRoute, isTaskWorkspaceRoute } from "./taskRouteKinds";
import type { PageCrossSlideContextValue } from "@/shared/hooks/useSwipePageTransition";
import type { useCockpitResource } from "@/shared/hooks/useCockpitResource";
import type { RemoteResource, BrowserTaskDetail } from "@/shared/lib/types";
import PageStackBelow from "./PageStackBelow";

type CockpitResource = ReturnType<typeof useCockpitResource>;

type Detail = RemoteResource<BrowserTaskDetail>;

export function usePageStackBelow({
  route,
  listRouteRef,
  crossSlide,
  pushing,
}: {
  route: Route;
  listRouteRef: RefObject<string>;
  crossSlide: PageCrossSlideContextValue | null;
  pushing: boolean;
}): { belowRoute: Route | null; leavingStackHandle: string | null } {
  const crossSlideActive = crossSlide?.active ?? false;
  const leavingRoute = crossSlide?.leavingRoute ?? null;
  const leavingStackHandle =
    crossSlideActive &&
    (route.kind === "dashboard" || route.kind === "project") &&
    leavingRoute?.handle &&
    isTaskStackRoute(leavingRoute)
      ? leavingRoute.handle ?? null
      : null;
  const belowRoute = (() => {
    if (!crossSlide?.belowActive && !pushing) return null;
    if (crossSlideActive && leavingRoute) {
      return (
        (route.kind === "dashboard" || route.kind === "project") &&
        isTaskWorkspaceRoute(leavingRoute) ? route : null
      );
    }
    return (
      isTaskWorkspaceRoute(route) && route.handle
        ? parseRoute(listRouteRef.current)
        : null
    );
  })();
  return { belowRoute, leavingStackHandle };
}

export function usePageStackBelowChrome({
  route,
  leavingRoute,
  leavingStackHandle,
  orchestrationChat,
  detail,
  cockpit,
  belowRoute,
  chrome,
  bottomNav,
  renderRouteOutlet,
  pushing,
  onPushEnd,
}: {
  route: Route;
  leavingRoute: Route | null;
  leavingStackHandle: string | null;
  orchestrationChat: boolean;
  detail: Detail;
  cockpit: CockpitResource["cockpit"];
  belowRoute: Route | null;
  chrome: ReactNode;
  bottomNav: ReactNode;
  renderRouteOutlet: (activeRoute: Route) => ReactNode;
  pushing: boolean;
  onPushEnd: () => void;
}): { isChatWorkspace: boolean; belowLayer: ReactNode } {
  const chromeRoute = leavingStackHandle && leavingRoute ? leavingRoute : route;
  const taskSessionLoaded =
    detail.data?.qualified_handle === chromeRoute.handle &&
    (cockpit.data !== null || detail.data?.session_capable === false);
  const diffReturnsToChat =
    chromeRoute.kind === "diff" &&
    chromeRoute.handle != null &&
    resolveTaskWorkspaceHash(chromeRoute.handle, {
      orchestrationChat,
      sessionCapable:
        !taskSessionLoaded || detailSessionCapable(detail.data, chromeRoute.handle, cockpit.data),
    }) === sessionHash(chromeRoute.handle);
  const isChatWorkspace =
    (chromeRoute.kind === "session" && orchestrationChat) ||
    diffReturnsToChat ||
    chromeRoute.kind === "browser" ||
    chromeRoute.kind === "global-browser";
  const belowLayer = createElement(
    PageStackBelow,
    {
      route: belowRoute,
      chrome: isChatWorkspace ? chrome : null,
      nav: isChatWorkspace ? bottomNav : null,
      pushing,
      onPushEnd,
      children: belowRoute ? renderRouteOutlet(belowRoute) : null,
    },
  );
  return { isChatWorkspace, belowLayer };
}
