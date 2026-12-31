import { parseRoute, type Route } from "@/shared/lib/routes";

export function routeStillOnDroppedTask(
  current: ReturnType<typeof parseRoute>,
  handle: string,
): boolean {
  return (
    (current.kind === "task" || current.kind === "diff" || current.kind === "session") &&
    current.handle === handle
  );
}

export function isListRoute(route: Route): boolean {
  return route.kind === "dashboard" || route.kind === "project";
}

export function surfaceKey(activeRoute: Route): string {
  if (activeRoute.kind === "task" && activeRoute.handle) {
    return `surface-task-${activeRoute.handle}`;
  }
  if (activeRoute.kind === "session") {
    return activeRoute.handle ? `surface-session-${activeRoute.handle}` : "surface-session-new";
  }
  if (activeRoute.kind === "diff" && activeRoute.handle) {
    return `surface-diff-${activeRoute.handle}`;
  }
  if (activeRoute.kind === "project" && activeRoute.project) {
    return `surface-project-${activeRoute.project}`;
  }
  return `surface-${activeRoute.kind}`;
}
