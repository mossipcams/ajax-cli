import {
  ActionIcon,
  Button,
  Group,
  MantineProvider,
  Skeleton as MantineSkeleton,
  Stack,
  Text,
  Title,
  VisuallyHidden,
} from "@mantine/core";
import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import {
  dashboardHash,
  parseRoute,
  projectHash,
  sessionHash,
  settingsHash,
  taskDiffHash,
  taskHash,
} from "@/shared/lib/routes";
import {
  cockpitRefreshIntervalMs,
  REFRESH_INTERVAL_ACTIVE_MS,
  versionPollIntervalMs,
  type PollingRouteKind,
} from "@/shared/lib/polling";
import ConnectionStatus from "@/shared/ui/ConnectionStatus";
import ResultPanel from "@/shared/ui/ResultPanel";
import {
  TaskList,
  TaskLoadError,
  NewTaskSheet,
  useTaskDetailResource,
  useTaskOperationMutation,
  buildActionConfirmMessage,
  commitConfirmedAction,
  type DropConfirmGit,
  type DropUndoHandles,
} from "@/features/task/public";
import DiffReview from "@/features/diff/DiffReview";
import SettingsView from "@/features/settings/SettingsView";
import { useOrchestrationChatEnabled } from "@/features/settings/public";
import {
  detailSessionCapable,
  openTaskWorkspaceHash,
  resolveTaskWorkspaceHash,
} from "@/features/task-workspace/public";
import { TrainingModal } from "@/features/training/public";
import TrainingPage from "@/features/training/TrainingPage";
import Skeleton from "@/shared/ui/Skeleton";
import AppViewport from "./AppViewport";
import AppShell from "./AppShell";
import RouteScroll, { readRouteScrollOffset } from "./RouteScroll";
import PageUnderlay from "./routes/PageUnderlay";
import WorkspaceStack from "./routes/WorkspaceStack";
import TaskWorkspaceRoute from "./routes/TaskWorkspaceRoute";
import { PULL_THRESHOLD } from "@/shared/gestures/pullToRefresh";
import { useHashRoute } from "@/shared/hooks/useHashRoute";
import { useRouteFocus } from "@/shared/hooks/useRouteFocus";
import { usePullToRefresh } from "@/shared/hooks/usePullToRefresh";
import { useVersionMonitor } from "@/shared/hooks/useVersionMonitor";
import { useCockpitResource } from "@/shared/hooks/useCockpitResource";
import { useHealthQuery } from "@/shared/hooks/useHealthQuery";
import { navigateHash, navigateBack } from "@/shared/navigation/hashHistory";
import { PageStackProvider, usePageStack, usePageStackView } from "@/shared/navigation/usePageStack";
import type { Route } from "@/shared/lib/routes";
import type { BrowserCockpitView, WebAction } from "@/shared/lib/types";
import {
  beginInteraction,
  capturePwaLaunch,
  capturePwaResume,
  captureRouteVisible,
  endTapToFeedback,
  endTapToOperationComplete,
  isNavigationPending,
  markNavigationStart,
} from "@/shared/lib/telemetry";
import { theme } from "./theme";
import { checkHealth, navigateToSignIn } from "@/shared/lib/api";
import { reloadCockpitDocument } from "@/shared/lib/reloadCockpitDocument";
import { filterByProject } from "@/shared/lib/state";
import { setupScreenWakeLock } from "@/shared/lib/screenWakeLock";
import { setupPresence } from "@/shared/lib/presence";

const RESUME_DEBOUNCE_MS = 750;

type ResultState = {
  id: number;
  message: string;
  output?: string | null;
  isError: boolean;
  onUndo?: () => void;
  onCommit?: () => void;
};

type PendingConfirmState = {
  action: WebAction;
  handle: string;
  interactionId: string;
};

function routeStillOnDroppedTask(
  current: ReturnType<typeof parseRoute>,
  handle: string,
): boolean {
  return (
    (current.kind === "task" || current.kind === "diff" || current.kind === "session") &&
    current.handle === handle
  );
}

function isListRoute(route: Route): boolean {
  return route.kind === "dashboard" || route.kind === "project";
}

function surfaceKey(activeRoute: Route): string {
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

export default function App() {
  return (
    <MantineProvider theme={theme} forceColorScheme="dark" deduplicateCssVariables={false}>
      <PageStackProvider>
        <AppContent />
      </PageStackProvider>
    </MantineProvider>
  );
}

function AppContent() {
  const route = useHashRoute();
  const orchestrationChat = useOrchestrationChatEnabled();
  const { data: healthData } = useHealthQuery();
  const healthBad = healthData?.report.healthy === false;
  const {
    cockpit,
    connection,
    connectionDetail,
    loadCockpit,
    applyCockpit,
    applyConnectionError,
    markConnected,
  } = useCockpitResource();
  const selectedProject = route.kind === "project" ? (route.project ?? null) : null;
  const listRouteRef = useRef(dashboardHash());
  if (route.kind === "dashboard") listRouteRef.current = dashboardHash();
  if (selectedProject) listRouteRef.current = projectHash(selectedProject);
  const stack = usePageStack();
  const motion = usePageStackView();
  const reveal = motion.reveal ? parseRoute(motion.reveal.hash) : null;
  const onWorkspace = (route.kind === "task" || route.kind === "session") && Boolean(route.handle);
  const underRoute = !onWorkspace ? null : motion.pushing ? parseRoute(listRouteRef.current) : reveal && isListRoute(reveal) ? reveal : null;
  useRouteFocus(route, motion.reveal !== null);
  const taskOpenHandle =
    route.kind === "task" || route.kind === "diff" || route.kind === "session" ? route.handle ?? null : null;
  const entranceClass =
    motion.entrance === "push" ? "ajax-swipe-enter-left" : motion.entrance === "slid" ? "ajax-swipe-enter-none" : undefined;
  const { detail, reload } = useTaskDetailResource(taskOpenHandle, {
    applyCockpit,
    applyConnectionError,
    markConnected,
  });
  const gitForPendingConfirm = useCallback(
    (handle: string): DropConfirmGit => {
      const cardGit = cockpit.data?.cards.find(
        (card) => card.qualified_handle === handle,
      )?.git;
      if (cardGit) return cardGit;
      if (detail.data?.qualified_handle === handle && detail.data.git) {
        return {
          unpushed_commits: detail.data.git.unpushed_commits,
          dirty: detail.data.git.dirty === true,
        };
      }
      return null;
    },
    [cockpit.data, detail.data],
  );
  const { updateAvailable, checkVersion } = useVersionMonitor();
  const executeOperation = useTaskOperationMutation();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [trainingOpen, setTrainingOpen] = useState(false);
  const [result, setResult] = useState<ResultState | null>(null);
  const resultIdRef = useRef(0);
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirmState | null>(null);
  const dropTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const dropHandles: DropUndoHandles = { dropTimerRef };
  const dropLeaveLatchRef = useRef<{ handle: string; left: boolean } | null>(null);
  const reloadLatchRef = useRef(false);
  const [pull, setPull] = useState({ distance: 0, dragging: false });
  const [documentVisibility, setDocumentVisibility] = useState<DocumentVisibilityState>(
    typeof document !== "undefined" ? document.visibilityState : "visible",
  );
  const cockpitRef = useRef(cockpit);
  cockpitRef.current = cockpit;
  const resumeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pwaLaunchCapturedRef = useRef(false);
  const hiddenAtRef = useRef<number | null>(null);
  const pendingPwaResumeRef = useRef<{
    hidden_ms: number;
    visibleAt: number;
    resumeToVisibleMs: number | null;
  } | null>(null);
  const scopedCards = cockpit.data ? filterByProject(cockpit.data.cards, selectedProject) : null;
  const needsYouCount =
    scopedCards?.filter(
      (card) => card.attention === "needs-you" || card.attention === "review",
    ).length ?? null;
  useEffect(() => {
    if (needsYouCount === null || !("setAppBadge" in navigator)) return;
    void Promise.resolve()
      .then(() => (needsYouCount > 0 ? navigator.setAppBadge(needsYouCount) : navigator.clearAppBadge()))
      .catch(() => undefined);
  }, [needsYouCount]);
  const countsInFilter = isListRoute(route) && (scopedCards?.length ?? 0) > 1;
  const statusText = (() => {
    if (needsYouCount === null) return cockpit.status === "error" ? "— unavailable" : "— loading";
    const cards = scopedCards ?? [];
    const parts: string[] = [];
    if (needsYouCount) {
      parts.push(`${needsYouCount} ${needsYouCount === 1 ? "needs" : "need"} you`);
    }
    const running = cards.filter((card) => card.status === "running").length;
    if (running) parts.push(`${running} running`);
    if (parts.length > 0) return parts.join(" · ");
    const total = cards.length;
    return `${total} ${total === 1 ? "task" : "tasks"}`;
  })();

  function showResult(
    message: string,
    output: string | null | undefined,
    isError: boolean,
    options?: {
      onUndo?: () => void;
      onCommit?: () => void;
      pendingConfirm?: PendingConfirmState;
    },
  ) {
    if (options?.pendingConfirm) {
      const pending = options.pendingConfirm;
      if (pending.action.action === "drop") {
        dropLeaveLatchRef.current = { handle: pending.handle, left: false };
      }
      setPendingConfirm(pending);
      return;
    }
    resultIdRef.current += 1;
    setResult({
      id: resultIdRef.current,
      message,
      output,
      isError,
      onUndo: options?.onUndo,
      onCommit: options?.onCommit,
    });
  }

  function dismissPendingConfirm() {
    setPendingConfirm(null);
  }

  function cancelPendingConfirm() {
    if (!pendingConfirm) return;
    endTapToOperationComplete(pendingConfirm.interactionId, {
      ok: false,
      op: pendingConfirm.action.action,
      error_kind: "undo",
    });
    dropLeaveLatchRef.current = null;
    dismissPendingConfirm();
  }

  const cancelPendingConfirmOnRouteChange = useEffectEvent(() => {
    if (!pendingConfirm) return;
    if (routeStillOnDroppedTask(route, pendingConfirm.handle)) return;
    cancelPendingConfirm();
  });

  useEffect(() => {
    cancelPendingConfirmOnRouteChange();
  }, [route.kind, route.handle]);

  const cancelPendingConfirmWhenTaskGone = useEffectEvent(() => {
    if (!pendingConfirm || !cockpit.data) return;
    if (cockpit.data.cards.some((card) => card.qualified_handle === pendingConfirm.handle)) return;
    cancelPendingConfirm();
  });

  useEffect(() => {
    cancelPendingConfirmWhenTaskGone();
  }, [cockpit.data]);

  function expirePendingConfirm() {
    if (!pendingConfirm) return;
    endTapToOperationComplete(pendingConfirm.interactionId, {
      ok: false,
      error_kind: "confirm_timeout",
    });
    dropLeaveLatchRef.current = null;
    dismissPendingConfirm();
  }

  function commitPendingConfirm() {
    if (!pendingConfirm) return;
    const { action, handle, interactionId } = pendingConfirm;
    dismissPendingConfirm();
    const stillOnDroppedTask = () => {
      if (dropLeaveLatchRef.current?.left) return false;
      return routeStillOnDroppedTask(parseRoute(window.location.hash), handle);
    };
    commitConfirmedAction(
      action,
      handle,
      interactionId,
      {
        onCockpit: applyCockpit,
        onResult: showResult,
        onMutated: () => {
          if (
            (route.kind === "task" || route.kind === "session") &&
            route.handle
          ) {
            reload();
          } else void loadCockpit();
        },
        isMounted: stillOnDroppedTask,
        onDismiss: () => {
          if (!stillOnDroppedTask()) {
            dropLeaveLatchRef.current = null;
            return;
          }
          dropLeaveLatchRef.current = null;
          go(dashboardHash());
        },
      },
      dropHandles,
      executeOperation,
    );
  }

  function whenIdle(callback: () => void): number {
    if (typeof requestIdleCallback === "function") return requestIdleCallback(callback);
    return setTimeout(callback, 1) as unknown as number;
  }

  function cancelIdle(handle: number) {
    if (typeof cancelIdleCallback === "function") cancelIdleCallback(handle);
    else clearTimeout(handle);
  }

  function go(hash: string, navigate: (hash: string) => void = navigateHash) {
    if (location.hash !== hash) {
      markNavigationStart(undefined, "hash");
    }
    navigate(hash);
  }

  function diffBackHash(handle: string): string {
    return resolveTaskWorkspaceHash(handle, {
      orchestrationChat,
      sessionCapable: detailSessionCapable(detail.data, handle, cockpitRef.current.data),
    });
  }

  function goBack(hash: string) {
    go(hash, navigateBack);
  }

  function openTask(handle: string, latestCockpit?: BrowserCockpitView) {
    const interactionId = beginInteraction("open_task");
    endTapToFeedback(interactionId, "nav_start");
    window.setTimeout(() => {
      const sessionCapable = (latestCockpit ?? cockpitRef.current.data)?.cards?.some(
        (card) => card.qualified_handle === handle && card.session_capable,
      );
      const hash = openTaskWorkspaceHash(handle, {
        orchestrationChat,
        sessionCapable: Boolean(sessionCapable),
      });
      markNavigationStart(undefined, "open_task");
      stack.push(hash);
      endTapToOperationComplete(interactionId, { ok: true, op: "open_task" });
    }, 0);
  }

  const pullToRefreshRef = usePullToRefresh({
    onRefresh: () => loadCockpit(),
    onDistance: (distance, dragging) => setPull({ distance, dragging }),
    scrollTop: () =>
      document.querySelector<HTMLElement>('[data-testid="route-scroll"]')?.scrollTop ?? 0,
  });

  const onShellMount = useEffectEvent(() => {
    void loadCockpit();
    return whenIdle(() => void checkVersion());
  });
  const emitPendingPwaResume = useEffectEvent((cockpit_ok: boolean) => {
    const pending = pendingPwaResumeRef.current;
    if (!pending) {
      return;
    }
    const resume_to_cockpit_ms = Math.round(performance.now() - pending.visibleAt);
    capturePwaResume({
      hidden_ms: pending.hidden_ms,
      resume_to_visible_ms: pending.resumeToVisibleMs ?? resume_to_cockpit_ms,
      resume_to_cockpit_ms,
      resume_debounce_ms: RESUME_DEBOUNCE_MS,
      online: navigator.onLine,
      cockpit_ok,
    });
    pendingPwaResumeRef.current = null;
  });
  const onShellResume = useEffectEvent(async () => {
    void checkVersion().then((available) => {
      if (available) reloadUpdateBanner();
    });
    await loadCockpit({ trailing: true });
    await new Promise<void>((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
    });
    const c = cockpitRef.current;
    const cockpit_ok =
      c.status === "ready" || (c.status === "stale" && c.data !== null);
    emitPendingPwaResume(cockpit_ok);
  });
  const scheduleShellResume = useEffectEvent(() => {
    if (resumeTimerRef.current !== null) clearTimeout(resumeTimerRef.current);
    resumeTimerRef.current = setTimeout(() => {
      resumeTimerRef.current = null;
      void onShellResume();
    }, RESUME_DEBOUNCE_MS);
  });
  const onShellVisibilityChange = useEffectEvent(() => {
    const wasHidden = documentVisibility === "hidden";
    const nowVisible = document.visibilityState === "visible";
    if (document.visibilityState === "hidden") {
      hiddenAtRef.current = performance.now();
    }
    setDocumentVisibility(document.visibilityState);
    if (nowVisible && wasHidden && hiddenAtRef.current !== null) {
      const visibleAt = performance.now();
      const hidden_ms = Math.round(visibleAt - hiddenAtRef.current);
      hiddenAtRef.current = null;
      pendingPwaResumeRef.current = {
        hidden_ms,
        visibleAt,
        resumeToVisibleMs: null,
      };
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          const pending = pendingPwaResumeRef.current;
          if (pending) {
            pending.resumeToVisibleMs = Math.round(
              performance.now() - pending.visibleAt,
            );
          }
        });
      });
    }
    if (nowVisible) {
      scheduleShellResume();
    }
  });
  useEffect(() => setupScreenWakeLock(), []);
  useEffect(() => setupPresence(), []);

  useEffect(() => {
    const idleHandle = onShellMount();
    const onResume = () => scheduleShellResume();
    const onVisibilityChange = () => onShellVisibilityChange();
    window.addEventListener("focus", onResume);
    window.addEventListener("pageshow", onResume);
    window.addEventListener("online", onResume);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      cancelIdle(idleHandle);
      if (resumeTimerRef.current !== null) clearTimeout(resumeTimerRef.current);
      window.removeEventListener("focus", onResume);
      window.removeEventListener("pageshow", onResume);
      window.removeEventListener("online", onResume);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, []);

  const wasListRouteRef = useRef(route.kind === "dashboard" || route.kind === "project");
  useEffect(() => {
    const isListRoute = route.kind === "dashboard" || route.kind === "project";
    if (isListRoute && !wasListRouteRef.current) void loadCockpit();
    wasListRouteRef.current = isListRoute;
  }, [loadCockpit, route.kind]);

  const fleetQuiet =
    cockpit.data !== null &&
    cockpit.data.cards.every((card) => (card.status || "").toLowerCase() === "idle");
  const pollingInput = {
    visibilityState: documentVisibility,
    routeKind: route.kind as PollingRouteKind,
    fleetQuiet,
  };
  const noCockpitProjection = cockpit.data === null;
  const hiddenStartupRetry = noCockpitProjection && cockpit.status === "error";
  const cockpitIntervalMs = hiddenStartupRetry
    ? REFRESH_INTERVAL_ACTIVE_MS
    : cockpitRefreshIntervalMs(pollingInput);
  const versionIntervalMs = versionPollIntervalMs(pollingInput);

  useEffect(() => {
    const cockpitTimer = window.setInterval(() => {
      if (!document.hidden || hiddenStartupRetry) void loadCockpit({ deferDuringGesture: true });
    }, cockpitIntervalMs);
    const versionTimer = window.setInterval(checkVersion, versionIntervalMs);
    return () => {
      window.clearInterval(cockpitTimer);
      window.clearInterval(versionTimer);
    };
  }, [checkVersion, cockpitIntervalMs, hiddenStartupRetry, loadCockpit, versionIntervalMs]);

  const sheetAllowed = route.kind === "dashboard" || route.kind === "project";
  useEffect(() => {
    if (sheetOpen && !sheetAllowed) {
      setSheetOpen(false);
    }
  }, [sheetAllowed, sheetOpen]);

  useEffect(() => {
    const latch = dropLeaveLatchRef.current;
    if (!latch) return;
    if (!routeStillOnDroppedTask(route, latch.handle)) latch.left = true;
  }, [route]);

  useEffect(() => {
    if (route.kind === "session" && !orchestrationChat) {
      go(route.handle ? taskHash(route.handle) : dashboardHash());
    }
  }, [route.kind, route.handle, orchestrationChat]);

  useEffect(() => {
    const kind = route.kind;
    if (kind === "task" && route.handle) {
      document.title = `${route.handle} — Ajax`;
    } else if (kind === "diff" && route.handle) {
      document.title = `${route.handle} diff — Ajax`;
    } else if (kind === "session" && route.handle) {
      document.title = `${route.handle} — Ajax`;
    } else if (kind === "session") {
      document.title = "New session — Ajax";
    } else if (kind === "settings") {
      document.title = "Settings — Ajax";
    } else if (kind === "training") {
      document.title = "Training — Ajax";
    } else if (kind === "project" && route.project) {
      document.title = `${route.project} — Ajax`;
    } else {
      document.title = "Ajax";
    }
  }, [route]);

  useEffect(() => {
    const kind = route.kind;
    const contentReady =
      kind === "settings" ||
      kind === "training" ||
      (kind === "session" && (!route.handle || detail.status !== "loading")) ||
      (kind === "task" && detail.status !== "loading" && detail.data) ||
      kind === "diff" ||
      cockpit.data !== null;
    if (!contentReady) {
      return;
    }
    if (isNavigationPending()) {
      captureRouteVisible({ to_route: window.location.hash });
    }
    if (!pwaLaunchCapturedRef.current) {
      pwaLaunchCapturedRef.current = true;
      capturePwaLaunch();
    }
  }, [route, detail.status, detail.data, cockpit.data]);

  useLayoutEffect(() => {
    stack.routeShown();
  }, [route, stack]);

  useLayoutEffect(() => {
    stack.setDestinations((direction) => {
      if (direction === "forward") {
        return route.kind === "task" && route.handle ? taskDiffHash(route.handle) : null;
      }
      if ((route.kind === "task" || route.kind === "session") && route.handle) return listRouteRef.current;
      if (route.kind === "diff" && route.handle) return diffBackHash(route.handle);
      return null;
    });
  });

  function renderWorkspaceStack(handle: string): ReactNode {
    const diffSelectedPr = route.kind === "diff" && route.handle === handle ? route.pr : undefined;

    return (
      <WorkspaceStack
        handle={handle}
        route={route}
        reveal={reveal && !isListRoute(reveal) ? reveal : null}
        surfaces={{
          task: (
            <TaskWorkspaceRoute
              kind="task"
              handle={handle}
              orchestrationChat={orchestrationChat}
              detail={detail}
              reload={reload}
              outletClassName={route.kind === "task" ? entranceClass : "ajax-swipe-enter-none"}
              onGo={go}
              onBack={() => goBack(listRouteRef.current)}
              onOpenDiff={() => go(taskDiffHash(handle))}
              onCockpit={applyCockpit}
              onResult={showResult}
              onDismiss={() => go(dashboardHash())}
              pendingConfirmAction={pendingConfirm?.action.action ?? null}
              onCancelPendingConfirm={cancelPendingConfirm}
            />
          ),
          session: orchestrationChat ? (
            <TaskWorkspaceRoute
              kind="session"
              handle={handle}
              orchestrationChat={orchestrationChat}
              detail={detail}
              reload={reload}
              outletClassName={route.kind === "session" ? entranceClass : "ajax-swipe-enter-none"}
              onGo={go}
              onBack={() => goBack(listRouteRef.current)}
              onOpenDiff={() => go(taskDiffHash(handle))}
              onCockpit={applyCockpit}
              onResult={showResult}
              onDismiss={() => go(dashboardHash())}
              pendingConfirmAction={pendingConfirm?.action.action ?? null}
              onCancelPendingConfirm={cancelPendingConfirm}
            />
          ) : null,
          diff: (
            <section
              className={route.kind === "diff" ? entranceClass : "ajax-swipe-enter-none"}
              data-outlet="diff"
              data-testid="outlet-diff"
              data-handle={handle}
            >
              {detail.status === "loading" ? (
                <Skeleton testid="task-skeleton" rows={6} />
              ) : detail.data ? (
                <DiffReview
                  handle={handle}
                  title={detail.data.title}
                  selectedPr={diffSelectedPr}
                  onBack={() =>
                    goBack(
                      resolveTaskWorkspaceHash(handle, {
                        orchestrationChat,
                        sessionCapable: detailSessionCapable(detail.data, handle, cockpitRef.current.data),
                      }),
                    )
                  }
                  onSelectPr={(pr) => {
                    go(taskDiffHash(handle, pr));
                  }}
                />
              ) : (
                <TaskLoadError
                  message={detail.error?.message ?? "Request failed"}
                  onBack={() => goBack(diffBackHash(handle))}
                  onRetry={reload}
                />
              )}
            </section>
          ),
        }}
      />
    );
  }

  function renderRouteOutlet(
    activeRoute: Route,
    options: {
      attachOutletRef?: boolean;
      outletClassName?: string;
    } = {},
  ): ReactNode {
    const attachOutletRef = options.attachOutletRef ?? false;
    const outletClassName = options.outletClassName;
    const outletKey = surfaceKey(activeRoute);

    if (activeRoute.kind === "settings") {
      return (
        <section
          key={outletKey}
          className={outletClassName || undefined}
          data-outlet="settings"
          data-testid="outlet-settings"
        >
          <SettingsView
            detailHandle={null}
            onResult={showResult}
            onBack={() => goBack(dashboardHash())}
            onRestarted={() => {
              go(dashboardHash());
              void loadCockpit();
            }}
          />
        </section>
      );
    }

    if (activeRoute.kind === "training") {
      return (
        <section
          key={outletKey}
          className={outletClassName || undefined}
          data-outlet="training"
          data-testid="outlet-training"
        >
          <TrainingPage onBack={() => goBack(dashboardHash())} />
        </section>
      );
    }

    if (activeRoute.kind === "session" && orchestrationChat && !activeRoute.handle) {
      return (
        <section
          key={outletKey}
          className={outletClassName || undefined}
          data-outlet="session"
          data-testid="outlet-session"
        >
          <NewTaskSheet
            repos={cockpit.data?.repos?.repos ?? []}
            cards={cockpit.data?.cards ?? []}
            selectedProject={selectedProject}
            orchestrationChat={orchestrationChat}
            onClose={() => go(dashboardHash())}
            onCockpit={applyCockpit}
            onOpenTask={(handle, latestCockpit) => openTask(handle, latestCockpit)}
          />
        </section>
      );
    }

    return (
      <section
        key={outletKey}
        ref={attachOutletRef ? pullToRefreshRef : undefined}
        className={outletClassName || undefined}
        data-outlet={activeRoute.kind === "project" ? "project" : "dashboard"}
        data-testid={activeRoute.kind === "project" ? "outlet-project" : "outlet-dashboard"}
      >
        <div
          className={`pull-track${pull.dragging ? " is-pulling" : ""}`}
          data-testid="pull-track"
          style={{ transform: pull.distance > 0 ? `translate3d(0px, ${pull.distance}px, 0px)` : undefined }}
        >
          <div
            className={`pull-indicator${pull.dragging ? " is-pulling" : ""}${pull.distance >= PULL_THRESHOLD ? " armed" : ""}`}
            data-testid="pull-indicator"
            aria-hidden="true"
          >
            <span className="pull-spinner" />
          </div>
          {cockpit.data ? (
            <TaskList
              cockpit={cockpit.data}
              selectedProject={selectedProject}
              onOpenTask={openTask}
              onCockpit={applyCockpit}
              onResult={showResult}
              onMutated={() => loadCockpit()}
              pendingConfirmAction={pendingConfirm?.action.action ?? null}
              onCancelPendingConfirm={cancelPendingConfirm}
            />
          ) : cockpit.status === "error" ? (
            <Text className="empty">Could not load tasks — {cockpit.error.message}</Text>
          ) : (
            <Stack gap="sm" mt="md" data-testid="dashboard-skeleton" aria-hidden="true">
              {[0, 1, 2, 3].map((row) => (
                <MantineSkeleton key={row} h={56} radius="sm" opacity={0.4} data-testid="skeleton-row" />
              ))}
            </Stack>
          )}
        </div>
      </section>
    );
  }

  const routeOutlet = taskOpenHandle
    ? renderWorkspaceStack(taskOpenHandle)
    : renderRouteOutlet(route, {
        attachOutletRef: true,
        outletClassName: entranceClass,
      });

  function releaseReloadLatchIfNavigationMissed() {
    reloadLatchRef.current = false;
  }

  function beginCockpitDocumentReload(): boolean {
    return reloadCockpitDocument(undefined, {
      onNavigationMissed: releaseReloadLatchIfNavigationMissed,
    });
  }

  function reloadUpdateBanner() {
    if (reloadLatchRef.current) return;
    reloadLatchRef.current = true;
    if (!beginCockpitDocumentReload()) {
      queueMicrotask(releaseReloadLatchIfNavigationMissed);
    }
  }

  function reloadConnectionOnce() {
    if (reloadLatchRef.current) return;
    reloadLatchRef.current = true;
    void (async () => {
      try {
        if (await checkHealth()) {
          if (!beginCockpitDocumentReload()) {
            queueMicrotask(releaseReloadLatchIfNavigationMissed);
          }
          return;
        }
        await loadCockpit({ trailing: true });
      } catch {
      }
      reloadLatchRef.current = false;
    })();
  }

  const connectionStatus = (
    <ConnectionStatus
      state={connection}
      holdErrors={cockpit.status === "stale"}
      detail={connectionDetail}
      onRetry={() => void loadCockpit({ trailing: true })}
      onReload={reloadConnectionOnce}
      onCopyDiagnostics={() => go(settingsHash())}
      onSignIn={() => void navigateToSignIn()}
    />
  );
  const chrome = (
    <div className="cockpit-chrome">
      <header>
        <Group className="bar" gap="sm" wrap="nowrap" mih={30}>
          <Title order={1} size="lg" fw={600} lts="-0.01em" flex="none">{selectedProject ?? "Ajax"}</Title>
          <Text className="status-line" size="sm" c="dark.3" truncate flex={1} miw={0} aria-live="polite" opacity={countsInFilter ? 0 : undefined}>
            {statusText}
          </Text>
          <ActionIcon className="settings-link" type="button" variant="subtle" color="var(--ink-soft)" size={32}
            data-health={healthBad ? "bad" : undefined}
            aria-label={healthBad ? "Settings, health issue" : undefined} onClick={() => go(settingsHash())}
          >
            <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-2.8 1.17V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-2.9-1.08l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 3.09 14H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.17-2.8l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 2.8-1.17V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 2.8 1.17l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 20.91 10H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
            <VisuallyHidden>Settings</VisuallyHidden>
            {healthBad ? (
              <span
                className="settings-link-dot"
                data-testid="settings-health-dot"
                aria-hidden="true"
              />
            ) : null}
          </ActionIcon>
          <span
            className={`live-dot${connection === "connected" ? " is-live" : ""}`}
            aria-hidden="true"
          />
        </Group>
        {connectionStatus}
      </header>

      <div className="page-lead">
        <Button className="update-banner" data-testid="update-banner" type="button" variant="default" fullWidth h={44} justify="space-between"
          hidden={!updateAvailable} onClick={reloadUpdateBanner}
        >
          Update ready — tap to reload
        </Button>
      </div>
    </div>
  );

  const bottomNav = (
    <Group component="nav" className="bottom-nav" grow gap="xs" wrap="nowrap" aria-label="Mobile navigation">
      <Button type="button" h={44} fz="md" fw={500} variant="subtle" color="#fff" c="dark.2" data-bottom-action="train" onClick={() => setTrainingOpen(true)}>
        Local
      </Button>
      <Button type="button" h={44} fz="md" fw={500} variant="light" color="#fff" c="ink" data-bottom-action="new-task" onClick={() => setSheetOpen(true)}>
        New
      </Button>
    </Group>
  );
  const sessionKnown = detail.data?.qualified_handle === route.handle && (cockpit.data !== null || detail.data?.session_capable === false);
  const isChatWorkspace =
    (route.kind === "session" && orchestrationChat) ||
    (route.kind === "diff" &&
      route.handle != null &&
      resolveTaskWorkspaceHash(route.handle, {
        orchestrationChat,
        sessionCapable: !sessionKnown || detailSessionCapable(detail.data, route.handle, cockpit.data),
      }) === sessionHash(route.handle));
  const nav = isChatWorkspace ? null : bottomNav;

  return (
    <AppViewport>
      <AppShell
        chrome={isChatWorkspace ? (connection === "stale session" || connection === "sign-in expired" ? connectionStatus : null) : chrome}
        nav={nav}
        className={isChatWorkspace ? "app-shell--session" : undefined}
      >
        {underRoute ? (
          <PageUnderlay
            scrollOffset={readRouteScrollOffset(underRoute)}
            chrome={isChatWorkspace ? chrome : null}
            nav={isChatWorkspace ? bottomNav : null}
            pushing={motion.pushing}
            onPushEnd={stack.pushEnded}
          >
            {renderRouteOutlet(underRoute, { outletClassName: "ajax-swipe-enter-none" })}
          </PageUnderlay>
        ) : null}
        <RouteScroll>{routeOutlet}</RouteScroll>
      </AppShell>

      {pendingConfirm ? (
        <ResultPanel
          message={buildActionConfirmMessage(
            pendingConfirm.action,
            pendingConfirm.handle,
            gitForPendingConfirm(pendingConfirm.handle),
          )}
          onConfirm={commitPendingConfirm}
          onCancelConfirm={cancelPendingConfirm}
          onConfirmTimeout={expirePendingConfirm}
          onDismiss={dismissPendingConfirm}
        />
      ) : null}

      {result && !pendingConfirm ? (
        <ResultPanel
          key={result.id}
          message={result.message}
          output={result.output}
          isError={result.isError}
          onUndo={result.onUndo}
          onCommit={result.onCommit}
          onDismiss={() => setResult((current) => (current?.id === result.id ? null : current))}
        />
      ) : null}

      {sheetOpen && sheetAllowed && (
        <NewTaskSheet
          repos={cockpit.data?.repos?.repos ?? []}
          cards={cockpit.data?.cards ?? []}
          selectedProject={selectedProject}
          orchestrationChat={orchestrationChat}
          onClose={() => setSheetOpen(false)}
          onCockpit={applyCockpit}
          onOpenTask={openTask}
        />
      )}

      <TrainingModal open={trainingOpen} onOpenChange={setTrainingOpen} />
    </AppViewport>
  );
}
