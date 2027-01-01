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
import { Badge, Group, NavLink, Paper, SegmentedControl, Stack, Text } from "@mantine/core";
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

function asksOperator(card: BrowserTaskCard): boolean {
  return card.attention === "needs-you" || card.attention === "review";
}

const FILTERS = {
  all: { label: "All", match: () => true },
  "needs-you": { label: "Needs you", match: asksOperator },
  running: { label: "Running", match: (card: BrowserTaskCard) => card.status === "running" },
};

type Filter = keyof typeof FILTERS;

function TaskDelegateRow({ delegate }: { delegate: BrowserCockpitDelegate }) {
  const label = cockpitDelegateLabel(delegate);
  const { tone, stateLabel } = cockpitDelegatePresentation(delegate.state);
  const stateTone = tone === "waiting" || tone === "error" ? ` tone-${tone}` : "";

  return (
    <li className="task-delegate-item">
      <NavLink
        component="a"
        noWrap
        className="task-delegate-row"
        px={0}
        py={6}
        mih={36}
        data-testid={`task-delegate-row-${delegate.run_id}`}
        href={sessionHash(delegate.session_handle)}
        aria-label={`${label}, ${stateLabel}`}
        onClick={(event) => event.stopPropagation()}
        leftSection={
          <span
            className={`status-dot tone-${tone}`}
            data-testid={`task-delegate-dot-${delegate.run_id}`}
            aria-hidden="true"
          />
        }
        label={
          <Text span inherit className="delegated-run-title">
            {label}
          </Text>
        }
        rightSection={
          <Text
            span
            size="xs"
            c={stateTone ? "var(--tone)" : "dark.2"}
            truncate
            className={`delegated-run-state${stateTone}`}
          >
            {stateLabel}
          </Text>
        }
      />
    </li>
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
  const wrapRef = useRef<HTMLDivElement>(null);
  const rowRef = useRef<HTMLDivElement>(null);
  const visibleActions = visibleTaskActions(card.actions);
  const time = card.last_activity_unix_secs;
  const inlineActions = visibleActions.filter(
    (action) =>
      !action.destructive &&
        action.action !== "create-pr" &&
        action.action !== "merge-pr",
  );
  const revealAction = visibleActions.find((action) => action.action === "drop");
  const menuActions = revealAction ? [...inlineActions, revealAction] : inlineActions;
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
    <Paper
      withBorder
      radius="sm"
      bg="dark.8"
      ref={wrapRef}
      role="listitem"
      className={[
        "task-row-wrap",
        `tone-${tone}`,
        revealAction ? "has-reveal" : "",
        offset > 0 ? "is-revealed-wrap" : "",
        dragging ? "is-dragging" : "",
        leaving ? "is-leaving" : "",
      ]
        .filter(Boolean)
        .join(" ")}
      data-handle={card.qualified_handle}
      inert={leaving ? true : undefined}
      aria-hidden={leaving ? true : undefined}
      data-testid={`task-row-wrap-${card.qualified_handle}`}
      style={wrapStyle}
      {...wrapRevealDismiss}
    >
      {revealAction ? (
        <div
          className="task-row-reveal"
          aria-hidden={offset <= 0}
          data-testid={`task-row-reveal-${card.qualified_handle}`}
          style={dragging ? { visibility: "visible" } : undefined}
        >
          <ActionBar
            actions={[revealAction]}
            handle={card.qualified_handle}
            onCockpit={onCockpit}
            onResult={onResult}
            onMutated={onMutated}
            pendingConfirmAction={pendingConfirmAction}
            onCancelPendingConfirm={onCancelPendingConfirm}
            git={rowGit}
          />
        </div>
      ) : null}
      <div
        ref={rowRef}
        role="button"
        tabIndex={0}
        className={className}
        data-ph-no-autocapture=""
        data-handle={card.qualified_handle}
        style={{
          transform: `translateX(-${offset}px)`,
          transition: dragging ? "background 120ms var(--ease)" : undefined,
        }}
        onClick={(event) => {
          if (isInlineActionTarget(event)) return;
          handleTap();
        }}
        onKeyDown={(event) => {
          if (event.key !== "Enter" && event.key !== " ") return;
          if (isInlineActionTarget(event)) return;
          event.preventDefault();
          handleTap();
        }}
      >
        <Group className="task-row-line" gap={10} wrap="nowrap" miw={0}>
          <Text
            span
            truncate
            className="task-row-title"
            size="md"
            lh={1.35}
            lts="-0.01em"
            flex={1}
            miw={0}
          >
            {card.title || card.qualified_handle}
          </Text>
          {time ? (
            <Text span className="task-row-time" size="xs" c="dark.2" flex="none">
              {relativeTime(time, nowSecs)}
            </Text>
          ) : null}
          {menuActions.length > 0 ? (
            <div className="task-row-actions">
              <ActionBar
                menu
                actions={menuActions}
                handle={card.qualified_handle}
                onCockpit={onCockpit}
                onResult={onResult}
                onMutated={onMutated}
                pendingConfirmAction={pendingConfirmAction}
                onCancelPendingConfirm={onCancelPendingConfirm}
                git={rowGit}
              />
            </div>
          ) : null}
        </Group>
        <Group className="task-row-line task-row-line-meta" gap="xs" wrap="nowrap" miw={0}>
          <Group component="span" className="task-row-meta" gap="xs" wrap="nowrap" flex={1} miw={0}>
            {statusInfo.label ? (
              <Badge
                component="span"
                classNames={{ label: "task-row-status" }}
                data-testid={`task-status-${card.qualified_handle}`}
                flex="none"
                variant="light"
                color="var(--tone)"
                radius="sm"
                size="lg"
                px={8}
                fz="xs"
                fw={500}
                tt="none"
                lts={0}
              >
                {statusInfo.label}
              </Badge>
            ) : null}
            {card.title ? (
              <Text span truncate size="sm" c="dark.2" className="task-row-handle" miw={0}>
                {card.qualified_handle}
              </Text>
            ) : null}
          </Group>
          {inlineActions.length > 0 ? (
            <div className="task-row-actions">
              <ActionBar
                compact
                actions={inlineActions.slice(0, 1)}
                handle={card.qualified_handle}
                onCockpit={onCockpit}
                onResult={onResult}
                onMutated={onMutated}
                pendingConfirmAction={pendingConfirmAction}
                onCancelPendingConfirm={onCancelPendingConfirm}
                git={rowGit}
              />
            </div>
          ) : null}
        </Group>
        {card.last_reply ? (
          <Text className="task-row-reply" size="sm" lh={1.4} c="dark.1" lineClamp={2}>
            {card.last_reply}
          </Text>
        ) : null}
      </div>
      {delegates.length > 0 ? (
        <Stack
          component="ul"
          gap={0}
          className="task-delegate-list"
          data-testid={`task-delegate-list-${card.qualified_handle}`}
          aria-label={`Delegates for ${delegateListLabel}`}
        >
          {delegates.map((delegate) => (
            <TaskDelegateRow key={delegate.run_id} delegate={delegate} />
          ))}
        </Stack>
      ) : null}
    </Paper>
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
  const listRef = useRef<HTMLDivElement>(null);
  const [pendingConfirmHandle, setPendingConfirmHandle] = useState<string | null>(null);
  const [nowSecs, setNowSecs] = useState(() => Math.floor(Date.now() / 1000));
  const [stableOrder, setStableOrder] = useState<string[]>([]);
  const [pointerHeld, setPointerHeld] = useState(false);
  const [filter, setFilter] = useState<Filter>("all");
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

  const scoped = useMemo(
    () => filterByProject(cockpit.cards, selectedProject),
    [cockpit.cards, selectedProject],
  );
  const activeFilter = scoped.length > 1 ? filter : "all";

  const calm = useMemo(
    () => sortCards(scoped.filter(FILTERS[activeFilter].match), stableOrder, { freeze: interacting }),
    [scoped, activeFilter, stableOrder, interacting],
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
      if (statusMeta(card.status).tone !== "running" && asksOperator(card)) {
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
      {scoped.length > 1 ? (
        <SegmentedControl
          fullWidth
          size="sm"
          radius="sm"
          mt="xs"
          withItemsBorders={false}
          styles={{ label: { paddingBlock: 8 } }}
          aria-label="Filter tasks"
          value={activeFilter}
          onChange={(value) => setFilter(value as Filter)}
          data={(Object.keys(FILTERS) as Filter[]).map((value) => ({
            value,
            label: (
              <>
                {FILTERS[value].label}{" "}
                <Text span inherit c="dark.2">
                  {scoped.filter(FILTERS[value].match).length}
                </Text>
              </>
            ),
          }))}
        />
      ) : null}

      {combined.length > 0 ? (
        <section className="tasks" aria-label="Tasks" onPointerDown={() => setPointerHeld(true)}>
          <Stack className="task-list" gap="xs" mt="xs" ref={listRef} role="list">
            {needsYou.map(renderRow)}
            {otherTasks.map(renderRow)}
          </Stack>
        </section>
      ) : null}

      {combined.length === 0 ? (
        <Text className="empty">
          {activeFilter !== "all"
            ? activeFilter === "running"
              ? "Nothing is running."
              : "Nothing needs you."
            : selectedProject && !projectKnown
            ? `Project ${selectedProject} doesn't exist.`
            : selectedProject
              ? `No tasks in ${selectedProject} yet — start one below.`
              : "All quiet — start a new task below."}
        </Text>
      ) : null}
    </>
  );
}
