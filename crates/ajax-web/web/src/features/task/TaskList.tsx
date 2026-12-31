import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type CSSProperties,
} from "react";
import { Block, List, ListItem } from "konsta/react";
import type { BrowserCockpitView, BrowserCockpitDelegate, BrowserTaskCard } from "@/shared/lib/types";
import { filterByProject, relativeTime, sortCards, statusMeta, taskRowStatus } from "@/shared/lib/state";
import { sessionHash } from "@/shared/lib/routes";
import {
  cockpitDelegateLabel,
  cockpitDelegatePresentation,
  cockpitDelegatesForCard,
} from "./cockpitDelegateView";
import { visibleTaskActions } from "./taskActions";
import ActionBar from "./ActionBar";
import { dropConfirmGitFromCard } from "./actionConfirmMessage";
import { useRowFlip } from "./useRowFlip";
import type { PendingConfirmRequest } from "./ActionBar";
import { useSwipeReveal } from "@/shared/hooks/useSwipeReveal";
import {
  REVEAL_AUTO_HIDE_MS,
  SWIPE_REVEAL_WIDTH,
  SWIPE_REVEAL_WIDTH_VAR,
} from "@/shared/gestures/swipeReveal";

interface Props {
  cockpit: BrowserCockpitView;
  selectedProject?: string | null;
  onOpenTask?: (handle: string) => void;
  onCockpit?: (cockpit: BrowserCockpitView) => void;
  onResult?: (
    message: string,
    output: string | null | undefined,
    isError: boolean,
    options?: {
      onUndo?: () => void;
      onCommit?: () => void;
      pendingConfirm?: PendingConfirmRequest;
    },
  ) => void;
  onMutated?: () => void;
  pendingConfirmAction?: string | null;
  onCancelPendingConfirm?: () => void;
}

interface ActionProps {
  onCockpit?: (cockpit: BrowserCockpitView) => void;
  onResult?: (
    message: string,
    output: string | null | undefined,
    isError: boolean,
    options?: {
      onUndo?: () => void;
      onCommit?: () => void;
      pendingConfirm?: PendingConfirmRequest;
    },
  ) => void;
  onMutated?: () => void;
  pendingConfirmAction?: string | null;
  onCancelPendingConfirm?: () => void;
}

function TaskDelegateRow({ delegate }: { delegate: BrowserCockpitDelegate }) {
  const label = cockpitDelegateLabel(delegate);
  const { tone, stateLabel } = cockpitDelegatePresentation(delegate.state);
  const stateTone = tone === "waiting" || tone === "error" ? ` tone-${tone}` : "";

  return (
    <ListItem
      href={sessionHash(delegate.session_handle)}
      chevron={false}
      colors={{ primaryTextIos: "text-ink", primaryTextMaterial: "text-ink", secondaryTextIos: "text-ink-muted", secondaryTextMaterial: "text-ink-muted" }}
      media={
        <span
          className={`status-dot tone-${tone}`}
          data-testid={`task-delegate-dot-${delegate.run_id}`}
          aria-hidden="true"
        />
      }
      titleFontSizeIos="text-[15px]"
      innerClassName="py-1"
      contentClassName="task-delegate-row ps-8"
      titleWrapClassName="gap-3 [&>:first-child]:min-w-0"
      mediaClassName="py-1 me-2.5 items-center"
      title={<span className="block truncate">{label}</span>}
      after={<span className={`delegated-run-state${stateTone}`}>{stateLabel}</span>}
      linkProps={{
        "data-testid": `task-delegate-row-${delegate.run_id}`,
        "aria-label": `${label}, ${stateLabel}`,
        onClick: (event: MouseEvent<HTMLAnchorElement>) => event.stopPropagation(),
      }}
    />
  );
}

interface TaskRowProps extends ActionProps {
  card: BrowserTaskCard;
  nowSecs: number;
  offset: number;
  onOffset: (handle: string, offset: number) => void;
  onRevealSettled: (handle: string, open: boolean) => void;
  revealedElsewhere: boolean;
  onDismissReveals: () => void;
  onOpenTask?: (handle: string) => void;
  leaving?: boolean;
}

const TaskRow = memo(function TaskRow({
  card,
  nowSecs,
  offset,
  onOffset,
  onRevealSettled,
  revealedElsewhere,
  onDismissReveals,
  onOpenTask,
  leaving = false,
  onCockpit,
  onResult,
  onMutated,
  pendingConfirmAction = null,
  onCancelPendingConfirm,
}: TaskRowProps) {
  const rowGit = dropConfirmGitFromCard(card);
  const statusInfo = taskRowStatus(card);
  const tone = statusInfo.tone;
  const wrapRef = useRef<HTMLElement>(null);
  const rowRef = useRef<HTMLElement>(null);
  const visibleActions = visibleTaskActions(card.actions);
  const time = card.last_activity_unix_secs;
  const inlineActions = visibleActions.filter(
    (action) =>
      !action.destructive &&
        action.action !== "create-pr" &&
        action.action !== "merge-pr",
  );
  const revealAction = visibleActions.find((action) => action.action === "drop");
  const [dragging, setDragging] = useState(false);

  useSwipeReveal(wrapRef, revealAction && !leaving
    ? {
        getInitialOffset: () => offset,
        onOffset: (next) => onOffset(card.qualified_handle, next),
        onOpenChange: (open) => onRevealSettled(card.qualified_handle, open),
        onDragChange: setDragging,
        ignoreSelector: ".task-row-reveal",
        target: rowRef,
      }
    : {});

  const handleTap = () => {
    if (offset > 0) {
      onOffset(card.qualified_handle, 0);
      return;
    }
    if (revealedElsewhere) {
      onDismissReveals();
      return;
    }
    onOpenTask?.(card.qualified_handle);
  };

  const isInlineActionTarget = (event: { target: EventTarget | null }) =>
    event.target instanceof Element && Boolean(event.target.closest(".task-row-actions"));

  const className = ["task-row", `tone-${tone}`, offset > 0 ? "is-revealed" : "", "ph-no-autocapture"]
    .filter(Boolean)
    .join(" ");

  const closeRevealUnlessAction = (event: MouseEvent<HTMLDivElement>) => {
    if (offset <= 0) return;
    if ((event.target as Element).closest(".task-row-reveal")) return;
    onOffset(card.qualified_handle, 0);
  };

  const closeRevealOnKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    closeRevealUnlessAction(event as unknown as MouseEvent<HTMLDivElement>);
  };

  const wrapRevealDismiss =
    !leaving && offset > 0
      ? {
          role: "button" as const,
          tabIndex: 0,
          "aria-label": "Close revealed actions",
          onClick: closeRevealUnlessAction,
          onKeyDown: closeRevealOnKeyDown,
        }
      : {};

  const wrapStyle = revealAction
    ? ({ [SWIPE_REVEAL_WIDTH_VAR]: `${SWIPE_REVEAL_WIDTH}px` } as CSSProperties)
    : undefined;

  const delegates = cockpitDelegatesForCard(card);
  const delegateListLabel = card.title || card.qualified_handle;

  return (
    <ListItem
      ref={wrapRef}
      className={["task-row-wrap", `tone-${tone}`, revealAction ? "has-reveal" : "", offset > 0 ? "is-revealed-wrap" : "", dragging ? "is-dragging" : "", leaving ? "is-leaving" : "", delegates.length > 0 ? "hairline-b [&::after]:left-4! [&::after]:w-[calc(100%-1rem)]!" : ""].filter(Boolean).join(" ")}
      data-handle={card.qualified_handle}
      inert={leaving ? true : undefined}
      aria-hidden={leaving ? true : undefined}
      data-testid={`task-row-wrap-${card.qualified_handle}`}
      style={wrapStyle}
      {...wrapRevealDismiss}
      link
      linkComponent="div"
      chevron={false}
      dividers={delegates.length === 0}
      strongTitle={false}
      colors={{ primaryTextIos: "text-ink", primaryTextMaterial: "text-ink", secondaryTextIos: "text-ink-muted", secondaryTextMaterial: "text-ink-muted" }}
      contentClassName={className}
      titleWrapClassName="gap-3 [&>:first-child]:min-w-0"
      linkProps={{
        ref: rowRef,
        role: "button",
        tabIndex: 0,
        "data-handle": card.qualified_handle,
        "data-ph-no-autocapture": "",
        style: {
          transform: `translateX(-${offset}px)`,
          transition: dragging ? "background 120ms var(--ease)" : undefined,
        },
        onClick: (event: MouseEvent<HTMLDivElement>) => {
          if (isInlineActionTarget(event)) return;
          handleTap();
        },
        onKeyDown: (event: KeyboardEvent<HTMLDivElement>) => {
          if (event.key !== "Enter" && event.key !== " ") return;
          if (isInlineActionTarget(event)) return;
          event.preventDefault();
          handleTap();
        },
      }}
      title={<span className="task-row-title block truncate">{card.title || card.qualified_handle}</span>}
      after={time ? <span className="task-row-time text-[13px] tabular-nums whitespace-nowrap">{relativeTime(time, nowSecs)}</span> : undefined}
      subtitle={
        <div className="flex w-full min-w-0 items-center gap-1.5 pb-1">
          <span className={`status-dot task-row-marker tone-${tone}`} aria-hidden="true" />
          <span className="task-row-meta flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden whitespace-nowrap">
            {statusInfo.label ? <span className="task-row-status flex-none whitespace-nowrap text-ink-muted">{statusInfo.label}</span> : null}
            {card.title ? <span className="task-row-handle min-w-0 overflow-hidden text-ellipsis whitespace-nowrap text-ink-muted">{card.qualified_handle}</span> : null}
          </span>
          {inlineActions.length > 0 ? (
            <div className="task-row-actions">
              <ActionBar actions={inlineActions} handle={card.qualified_handle} onCockpit={onCockpit} onResult={onResult} onMutated={onMutated} pendingConfirmAction={pendingConfirmAction} onCancelPendingConfirm={onCancelPendingConfirm} git={rowGit} compact />
            </div>
          ) : null}
        </div>
      }
      text={card.last_reply ? <span className="task-row-reply text-ink-soft">{card.last_reply}</span> : undefined}
    >
      {revealAction ? (
        <div className="task-row-reveal" aria-hidden={offset <= 0} data-testid={`task-row-reveal-${card.qualified_handle}`} style={dragging ? { visibility: "visible" } : undefined}>
          <ActionBar actions={[revealAction]} handle={card.qualified_handle} onCockpit={onCockpit} onResult={onResult} onMutated={onMutated} pendingConfirmAction={pendingConfirmAction} onCancelPendingConfirm={onCancelPendingConfirm} git={rowGit} />
        </div>
      ) : null}
      {delegates.length > 0 ? (
        <List nested dividers={false} className="task-delegate-list my-0 pb-2" data-testid={`task-delegate-list-${card.qualified_handle}`} aria-label={`Delegates for ${delegateListLabel}`}>
          {delegates.map((delegate) => (
            <TaskDelegateRow key={delegate.run_id} delegate={delegate} />
          ))}
        </List>
      ) : null}
    </ListItem>
  );
});

export default function TaskList({
  cockpit,
  selectedProject = null,
  onOpenTask,
  onCockpit,
  onResult,
  onMutated,
  pendingConfirmAction = null,
  onCancelPendingConfirm,
}: Props) {
  const [offsets, setOffsets] = useState<Record<string, number>>({});
  const listRef = useRef<HTMLElement>(null);
  const [pendingConfirmHandle, setPendingConfirmHandle] = useState<string | null>(null);
  const [nowSecs, setNowSecs] = useState(() => Math.floor(Date.now() / 1000));
  const [stableOrder, setStableOrder] = useState<string[]>([]);
  const [pointerHeld, setPointerHeld] = useState(false);
  const autoHideTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const revealedHandleRef = useRef<string | null>(null);

  const clearAutoHide = useCallback(() => {
    if (autoHideTimerRef.current !== null) {
      clearTimeout(autoHideTimerRef.current);
      autoHideTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => clearAutoHide(), [clearAutoHide]);

  useEffect(() => {
    if (pendingConfirmAction === null) setPendingConfirmHandle(null);
  }, [pendingConfirmAction]);

  useEffect(() => {
    if (pendingConfirmHandle === null) return;
    if ((offsets[pendingConfirmHandle] ?? 0) < SWIPE_REVEAL_WIDTH) return;
    clearAutoHide();
  }, [pendingConfirmHandle, offsets, clearAutoHide]);

  useEffect(() => {
    let timer: ReturnType<typeof setInterval> | undefined;

    const syncNowSecs = () => setNowSecs(Math.floor(Date.now() / 1000));

    const startTicker = () => {
      if (timer !== undefined) return;
      syncNowSecs();
      timer = setInterval(syncNowSecs, 60_000);
    };

    const stopTicker = () => {
      if (timer === undefined) return;
      clearInterval(timer);
      timer = undefined;
    };

    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") startTicker();
      else stopTicker();
    };

    if (document.visibilityState === "visible") startTicker();
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      stopTicker();
    };
  }, []);

  const scheduleAutoHide = useCallback(
    (handle: string) => {
      clearAutoHide();
      revealedHandleRef.current = handle;
      if (pendingConfirmHandle === handle) return;
      autoHideTimerRef.current = setTimeout(() => {
        autoHideTimerRef.current = null;
        revealedHandleRef.current = null;
        setOffsets((prev) => {
          if ((prev[handle] ?? 0) <= 0) return prev;
          return { ...prev, [handle]: 0 };
        });
      }, REVEAL_AUTO_HIDE_MS);
    },
    [clearAutoHide, pendingConfirmHandle],
  );

  useEffect(() => {
    const handle = revealedHandleRef.current;
    if (!handle || pendingConfirmHandle !== null) return;
    if ((offsets[handle] ?? 0) < SWIPE_REVEAL_WIDTH) return;
    scheduleAutoHide(handle);
  }, [pendingConfirmHandle, offsets, scheduleAutoHide]);

  const revealedHandle = useMemo(
    () => Object.keys(offsets).find((handle) => offsets[handle] > 0) ?? null,
    [offsets],
  );

  const setOffset = useCallback(
    (handle: string, offset: number) => {
      if (offset <= 0) {
        if (revealedHandleRef.current === handle) {
          clearAutoHide();
          revealedHandleRef.current = null;
        }
        setOffsets((prev) => ({ ...prev, [handle]: 0 }));
        return;
      }
      if (revealedHandleRef.current !== handle) clearAutoHide();
      setOffsets((prev) => {
        const next: Record<string, number> = {};
        for (const key of Object.keys(prev)) next[key] = 0;
        next[handle] = offset;
        return next;
      });
    },
    [clearAutoHide],
  );

  const onRevealSettled = useCallback(
    (handle: string, open: boolean) => {
      if (open) scheduleAutoHide(handle);
      else if (revealedHandleRef.current === handle) {
        clearAutoHide();
        revealedHandleRef.current = null;
      }
    },
    [clearAutoHide, scheduleAutoHide],
  );

  const dismissReveals = useCallback(() => {
    clearAutoHide();
    revealedHandleRef.current = null;
    setOffsets((prev) => {
      if (!Object.values(prev).some((offset) => offset > 0)) return prev;
      return Object.fromEntries(Object.keys(prev).map((handle) => [handle, 0]));
    });
  }, [clearAutoHide]);

  useEffect(() => {
    if (revealedHandle === null) return;
    const dismissOnOutsideTap = (event: Event) => {
      const target = event.target;
      if (target instanceof Element) {
        if (target.closest(".task-row") && !target.closest(".task-row-actions")) return;
        if (target.closest(".task-row-wrap")?.getAttribute("data-handle") === revealedHandle) return;
      }
      dismissReveals();
    };
    document.addEventListener("pointerdown", dismissOnOutsideTap);
    document.addEventListener("click", dismissOnOutsideTap);
    return () => {
      document.removeEventListener("pointerdown", dismissOnOutsideTap);
      document.removeEventListener("click", dismissOnOutsideTap);
    };
  }, [revealedHandle, dismissReveals]);

  const pendingConfirmWasSetRef = useRef(false);

  useEffect(() => {
    if (pendingConfirmAction !== null) {
      pendingConfirmWasSetRef.current = true;
      return;
    }
    if (!pendingConfirmWasSetRef.current) return;
    pendingConfirmWasSetRef.current = false;
    if (pendingConfirmHandle !== null) setOffset(pendingConfirmHandle, 0);
  }, [pendingConfirmAction, pendingConfirmHandle, setOffset]);

  const handleResult = useCallback(
    (
      message: string,
      output: string | null | undefined,
      isError: boolean,
      options?: {
        onUndo?: () => void;
        onCommit?: () => void;
        pendingConfirm?: PendingConfirmRequest;
      },
    ) => {
      if (options?.pendingConfirm) {
        setPendingConfirmHandle(options.pendingConfirm.handle);
      } else {
        setPendingConfirmHandle(null);
      }
      onResult?.(message, output, isError, options);
    },
    [onResult],
  );


  const interacting = pointerHeld || revealedHandle !== null || pendingConfirmHandle !== null;

  useEffect(() => {
    if (!pointerHeld) return;
    const release = () => setPointerHeld(false);
    const releaseOnCancel = (event: PointerEvent) => {
      if (event.pointerType !== "touch") release();
    };
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", releaseOnCancel);
    window.addEventListener("touchend", release);
    window.addEventListener("touchcancel", release);
    return () => {
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", releaseOnCancel);
      window.removeEventListener("touchend", release);
      window.removeEventListener("touchcancel", release);
    };
  }, [pointerHeld]);

  const calm = useMemo(
    () =>
      sortCards(filterByProject(cockpit.cards, selectedProject), stableOrder, {
        freeze: interacting,
      }),
    [cockpit.cards, selectedProject, stableOrder, interacting],
  );

  useEffect(() => {
    const next = calm.map((card) => card.qualified_handle);
    setStableOrder((prev) => {
      if (next.length === prev.length && next.every((handle, i) => handle === prev[i])) {
        return prev;
      }
      return next;
    });
  }, [calm]);

  useEffect(() => {
    const rendered = new Set(calm.map((card) => card.qualified_handle));
    setOffsets((prev) => {
      const next = Object.fromEntries(Object.entries(prev).filter(([handle]) => rendered.has(handle)));
      return Object.keys(next).length === Object.keys(prev).length ? prev : next;
    });
  }, [calm]);

  const { leaving, isLeaving } = useRowFlip(listRef, calm);

  const combined = useMemo(() => {
    if (leaving.length === 0) return calm;
    const merged = [...calm];
    for (const row of [...leaving].sort((a, b) => a.index - b.index)) {
      merged.splice(Math.min(row.index, merged.length), 0, row.card);
    }
    return merged;
  }, [calm, leaving]);

  const { needsYou, otherTasks } = useMemo(() => {
    const needs: BrowserTaskCard[] = [];
    const others: BrowserTaskCard[] = [];
    for (const card of combined) {
      const isRunning = statusMeta(card.status).tone === "running";
      if (!isRunning && (card.attention === "needs-you" || card.attention === "review")) {
        needs.push(card);
      } else {
        others.push(card);
      }
    }
    return { needsYou: needs, otherTasks: others };
  }, [combined]);

  const projectKnown = selectedProject
    ? cockpit.repos.repos.some((repo) => repo.name === selectedProject)
    : true;

  const rowProps = {
    nowSecs,
    onOffset: setOffset,
    onRevealSettled,
    onDismissReveals: dismissReveals,
    onOpenTask,
    onCockpit,
    onResult: handleResult,
    onMutated,
    pendingConfirmAction,
    onCancelPendingConfirm,
  };

  const renderRow = (card: BrowserTaskCard) => (
    <TaskRow
      key={card.qualified_handle}
      card={card}
      offset={offsets[card.qualified_handle] ?? 0}
      revealedElsewhere={revealedHandle !== null && revealedHandle !== card.qualified_handle}
      leaving={isLeaving(card.qualified_handle)}
      {...rowProps}
    />
  );

  return (
    <>
      {combined.length > 0 ? (
        <List
          component="section"
          strong
          inset
          ref={listRef}
          className="tasks task-list mx-0! mt-2 mb-0"
          colors={{ strongBgIos: "bg-paper-tint", strongBgMaterial: "bg-paper-tint" }}
          aria-label="Tasks"
          onPointerDown={() => setPointerHeld(true)}
        >
          {needsYou.map(renderRow)}
          {otherTasks.map(renderRow)}
        </List>
      ) : null}

      {combined.length === 0 ? (
        <Block className="empty">
          {selectedProject && !projectKnown
            ? `Project ${selectedProject} doesn't exist.`
            : selectedProject
              ? `No tasks in ${selectedProject} yet — start one below.`
              : "All quiet — start a new task below."}
        </Block>
      ) : null}
    </>
  );
}
