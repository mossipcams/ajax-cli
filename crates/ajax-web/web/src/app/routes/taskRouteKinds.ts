import type { Route } from "@/shared/lib/routes";

export function isTaskStackRoute(route: Route): boolean {
  return (
    route.kind === "task" ||
    route.kind === "session" ||
    route.kind === "diff" ||
    route.kind === "browser"
  );
}

export function isTaskWorkspaceRoute(route: Route): boolean {
  return route.kind === "task" || route.kind === "session" || route.kind === "browser";
}
