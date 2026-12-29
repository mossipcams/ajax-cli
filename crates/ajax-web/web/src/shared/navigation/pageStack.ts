import { EDGE_ZONE_PX, isEdgeArmingExcluded, startPageGesture, type PageDirection, type PageGesture, type PageRelease } from "./pageGesture";

import { navigateHash } from "./hashHistory";

import { parseRoute } from "@/shared/lib/routes";

import { gestureBusyGate } from "@/shared/lib/cockpitPoll";

import { captureSwipe, markNavigationStart } from "@/shared/lib/telemetry";

import { shouldSuppressPageSwipe } from "@/shared/lib/terminalSelecting";

export const PAGE_SETTLE_MS = 220;

const PAGE_LAND_CAP_MS = 1000;

export function settleDurationMs(remainingPx: number, speedPxPerMs: number): number {
  if (remainingPx <= 0) return 0;
  return speedPxPerMs > 0.45 ? Math.min(220, Math.max(80, Math.round(remainingPx / speedPxPerMs))) : PAGE_SETTLE_MS;
}

export interface PageStackView {
  entrance: "push" | "slid" | null;
  pushing: boolean;
  reveal: { hash: string; direction: PageDirection } | null;
}

export interface PageOptions {
  onBack?: () => void;
  onForward?: () => void;
  ignore?: (target: EventTarget | null) => boolean;
  capture?: boolean;
}

export interface PageStack {
  subscribe(listener: () => void): () => void;
  getSnapshot(): PageStackView;
  setDestinations(resolve: (direction: PageDirection) => string | null): void;
  setUnderlay(element: HTMLElement | null): void;
  attachPage(page: HTMLElement, options: () => PageOptions): () => void;
  back(page: HTMLElement | null): void;
  push(hash: string): void;
  pushEnded(): void;
  routeShown(): void;
}

interface Move {
  page: HTMLElement;
  width: number;
  direction: PageDirection;
  from: string;
  destination: string | null;
  entrance: PageStackView["entrance"];
  x: number;
}

type State =
  | { kind: "rest" }
  | { kind: "peek"; page: HTMLElement; width: number; gesture: PageGesture; from: string; entrance: PageStackView["entrance"] }
  | { kind: "drag"; move: Move; gesture: PageGesture }
  | { kind: "settle"; move: Move; commit: boolean; target: number; startedAt: number; ms: number; startX: number; velocity: number; distance: number; durationMs: number; reported: boolean }
  | { kind: "land"; move: Move };

const isLive = (hash: string): boolean => {
  const kind = parseRoute(hash).kind;
  return kind === "task" || kind === "session";
};

const isBlocked = (hash: string): boolean => {
  const kind = parseRoute(hash).kind;
  return kind === "dashboard" || kind === "project";
};

export function createPageStack(): PageStack {
  const pages = new Map<HTMLElement, () => PageOptions>();
  const listeners = new Set<() => void>();
  let view: PageStackView = { entrance: null, pushing: false, reveal: null };
  let state: State = { kind: "rest" };
  let cleanup: Array<() => void> = [];
  let gateHeld = false;
  let underlayEl: HTMLElement | null = null;
  let resolver: ((direction: PageDirection) => string | null) | null = null;
  let pendingPush: string | null = null;
  let placeFrameId: number | null = null;
  let placeCleanupRegistered = false;

  const setView = (next: PageStackView): void => {
    if (next.entrance === view.entrance && next.pushing === view.pushing && (next.reveal === view.reveal || (next.reveal === null && view.reveal === null) || (next.reveal !== null && view.reveal !== null && next.reveal.hash === view.reveal.hash && next.reveal.direction === view.reveal.direction))) return;
    view = next;
    for (const listener of [...listeners]) listener();
  };

  const runCleanup = (): void => {
    const steps = cleanup;
    cleanup = [];
    for (const step of steps) step();
    placeFrameId = null;
    placeCleanupRegistered = false;
  };

  const addTimer = (id: ReturnType<typeof setTimeout>): void => {
    cleanup.push(() => clearTimeout(id));
  };

  const gate = (on: boolean): void => {
    if (on && !gateHeld) {
      gateHeld = true;
      gestureBusyGate.begin();
    } else if (!on && gateHeld) {
      gateHeld = false;
      gestureBusyGate.end();
    }
  };

  const destOf = (direction: PageDirection): string | null => (resolver ? resolver(direction) : null);

  const reveal = (direction: PageDirection): string | null => {
    const destination = destOf(direction);
    if (destination !== null && !isLive(destination) && view.reveal?.hash !== destination) setView({ ...view, pushing: false, reveal: { hash: destination, direction } });
    return destination;
  };

  const clearStyles = (el: HTMLElement, scrim: boolean): void => {
    el.style.transform = "";
    el.style.transition = "";
    el.style.willChange = "";
    if (!scrim) {
      el.removeAttribute("data-page-motion");
      return;
    }
    const inner = el.querySelector(".page-stack-below-scrim");
    if (inner instanceof HTMLElement) {
      inner.style.opacity = "";
      inner.style.transition = "";
    }
  };

  const placeUnderlay = (direction: PageDirection, width: number, x: number, ms: number | null): void => {
    if (underlayEl === null) return;
    const el = underlayEl;
    if (direction === "back") {
      const p = Math.min(1, Math.max(0, x / width));
      el.style.transform = `translate3d(${-0.3 * width + 0.3 * width * p}px, 0, 0)`;
      const scrim = el.querySelector(".page-stack-below-scrim");
      if (scrim instanceof HTMLElement) {
        scrim.style.opacity = `${0.1 * (1 - p)}`;
        scrim.style.transition = ms === null ? "none" : `opacity ${ms}ms var(--ease-spring)`;
      }
    } else el.style.transform = `translate3d(${width + x}px, 0, 0)`;
    el.style.transition = ms === null ? "none" : `transform ${ms}ms var(--ease-spring)`;
    el.style.willChange = "transform";
  };

  const place = (move: Move, x: number, ms: number | null): void => {
    move.page.style.transform = x === 0 ? "" : `translate3d(${x}px, 0, 0)`;
    move.page.style.transition = ms === null ? "none" : `transform ${ms}ms var(--ease-spring)`;
    placeUnderlay(move.direction, move.width, x, ms);
  };

  const current = (): { page: HTMLElement | null; entrance: PageStackView["entrance"] } => {
    if (state.kind === "peek") return { page: state.page, entrance: state.entrance };
    if (state.kind === "drag" || state.kind === "settle" || state.kind === "land") return { page: state.move.page, entrance: state.move.entrance };
    return { page: null, entrance: view.entrance };
  };

  const toRest = (entrance: PageStackView["entrance"]): void => {
    const { page } = current();
    runCleanup();
    if (page !== null) clearStyles(page, false);
    if (underlayEl !== null) clearStyles(underlayEl, true);
    gate(false);
    state = { kind: "rest" };
    setView({ entrance, pushing: false, reveal: null });
  };

  const scheduleReveal = (move: Move): void => {
    if (move.destination === null || !isLive(move.destination) || view.reveal?.hash === move.destination) return;
    let done = false;
    const revealOnce = (): void => {
      if (done) return;
      done = true;
      if (state.kind === "settle" && state.move === move) setView({ ...view, reveal: { hash: move.destination as string, direction: move.direction } });
    };
    let frameId: number | null = null;
    frameId = requestAnimationFrame(() => {
      frameId = requestAnimationFrame(revealOnce);
    });
    cleanup.push(() => {
      if (frameId !== null) cancelAnimationFrame(frameId);
    });
    addTimer(setTimeout(revealOnce, 60));
  };

  const finishSettle = (optionsOverride?: () => PageOptions): void => {
    if (state.kind !== "settle") return;
    const s = state;
    if (!s.reported) {
      s.reported = true;
      captureSwipe({
        direction: s.move.direction === "back" ? "right" : "left",
        duration_ms: s.durationMs,
        distance_px: s.distance,
        page_width_px: s.move.width,
        velocity_px_per_ms: s.durationMs === 0 ? 0 : Math.round((s.distance / s.durationMs) * 1000) / 1000,
        completed: s.commit,
        cancelled: !s.commit,
        settle_ms: Math.round(performance.now() - s.startedAt),
        from_route: s.move.from,
        ...(s.commit && s.move.destination !== null ? { to_route: s.move.destination } : {}),
      });
    }
    if (!s.commit) {
      toRest(s.move.entrance);
      return;
    }
    const move = s.move;
    runCleanup();
    state = { kind: "land", move };
    addTimer(setTimeout(() => {
      if (state.kind === "land" && state.move === move) toRest(move.entrance);
    }, PAGE_LAND_CAP_MS));
    markNavigationStart(move.from, "swipe");
    const getter = optionsOverride ?? pages.get(move.page);
    if (getter) {
      const opts = getter();
      if (move.direction === "back") opts.onBack?.();
      else opts.onForward?.();
    }
  };

  const settle = (move: Move, commit: boolean, release: PageRelease): void => {
    runCleanup();
    const target = commit ? (move.direction === "back" ? move.width : -move.width) : 0;
    const startX = move.x;
    const ms = settleDurationMs(Math.abs(target - startX), Math.abs(release.velocity));
    place(move, startX, null);
    void move.page.getBoundingClientRect();
    place(move, target, ms);
    state = { kind: "settle", move, commit, target, startedAt: performance.now(), ms, startX, velocity: release.velocity, distance: release.distance, durationMs: release.durationMs, reported: false };
    if (commit) scheduleReveal(move);
    if (ms === 0) {
      finishSettle();
      return;
    }
    const onTransitionEnd = (event: TransitionEvent): void => {
      if (event.target === move.page && event.propertyName === "transform") finishSettle();
    };
    move.page.addEventListener("transitionend", onTransitionEnd, true);
    cleanup.push(() => move.page.removeEventListener("transitionend", onTransitionEnd, true));
    addTimer(setTimeout(finishSettle, ms + 40));
  };

  const enterDrag = (move: Move, gesture: PageGesture): void => {
    runCleanup();
    state = { kind: "drag", move, gesture };
    gate(true);
    move.page.dataset.pageMotion = move.direction;
    if (view.pushing) setView({ ...view, pushing: false });
    reveal(move.direction);
  };

  const arm = (source: Extract<State, { kind: "peek" }>, offset: number, event: TouchEvent): void => {
    if (event.cancelable) event.preventDefault();
    const direction = source.gesture.direction as PageDirection;
    const move: Move = { page: source.page, width: source.width, direction, from: source.from, destination: destOf(direction), entrance: source.entrance, x: offset };
    enterDrag(move, source.gesture);
    place(move, offset, null);
  };

  const schedulePlace = (move: Move): void => {
    if (placeFrameId !== null) return;
    const id = requestAnimationFrame(() => {
      placeFrameId = null;
      if (state.kind === "drag" && state.move === move) place(move, move.x, null);
    });
    placeFrameId = id;
    if (!placeCleanupRegistered) {
      placeCleanupRegistered = true;
      cleanup.push(() => {
        if (placeFrameId !== null) cancelAnimationFrame(placeFrameId);
      });
    }
  };

  const point = (event: TouchEvent): { x: number; y: number } | null => {
    const touch = event.changedTouches[0] ?? event.touches[0];
    if (!touch) return null;
    return { x: touch.clientX, y: touch.clientY };
  };

  const timeOf = (event: TouchEvent): number => event.timeStamp || performance.now();

  const onTouchStart = (page: HTMLElement, options: () => PageOptions, event: TouchEvent): void => {
    const p = point(event);
    if (!p) return;
    if (state.kind === "land") return;
    if (state.kind === "settle" && state.commit) return;
    if (state.kind === "settle" && !state.commit) finishSettle();
    if (event.touches.length > 1) {
      toRest(current().entrance);
      return;
    }
    const opts = options();
    if (opts.ignore?.(event.target) || shouldSuppressPageSwipe(event.target)) return;
    if (state.kind === "drag" || state.kind === "peek") toRest(current().entrance);
    const width = page.clientWidth || window.innerWidth;
    const canBack = Boolean(opts.onBack) && !isBlocked(location.hash);
    const edge = p.x - page.getBoundingClientRect().left <= EDGE_ZONE_PX && !isEdgeArmingExcluded(event.target);
    const gesture = startPageGesture({ x: p.x, y: p.y, t: timeOf(event), width, edge, canBack, canForward: Boolean(opts.onForward) });
    state = { kind: "peek", page, width, gesture, from: location.hash, entrance: view.entrance };
    if (view.pushing) setView({ ...view, pushing: false });
    if (edge && canBack) reveal("back");
  };

  const onTouchMove = (page: HTMLElement, options: () => PageOptions, event: TouchEvent): void => {
    void page;
    if (event.touches.length > 1) {
      if (state.kind === "settle" || state.kind === "land") return;
      toRest(current().entrance);
      return;
    }
    if (state.kind !== "peek" && state.kind !== "drag") return;
    if (options().ignore?.(event.target) || shouldSuppressPageSwipe(event.target)) {
      toRest(current().entrance);
      return;
    }
    const p = point(event);
    if (!p) return;
    const t = timeOf(event);
    if (state.kind === "peek") {
      const offset = state.gesture.move(p.x, p.y, t);
      if (offset !== null) arm(state, offset, event);
    } else if (state.kind === "drag") {
      const offset = state.gesture.move(p.x, p.y, t);
      if (offset !== null) {
        if (event.cancelable) event.preventDefault();
        state.move.x = offset;
        schedulePlace(state.move);
      }
    }
  };

  const onTouchEnd = (page: HTMLElement, event: TouchEvent): void => {
    void page;
    if (state.kind === "peek") toRest(state.entrance);
    else if (state.kind === "drag") {
      const release = state.gesture.release(timeOf(event));
      if (release === null) toRest(state.move.entrance);
      else {
        state.move.x = release.offset;
        settle(state.move, release.commit !== null, release);
      }
    }
  };

  const onTouchCancel = (): void => {
    if (state.kind === "peek" || state.kind === "drag") toRest(current().entrance);
  };

  const attachPage = (page: HTMLElement, options: () => PageOptions): (() => void) => {
    const capture = options().capture ?? true;
    const start = (event: TouchEvent): void => onTouchStart(page, options, event);
    const move = (event: TouchEvent): void => onTouchMove(page, options, event);
    const end = (event: TouchEvent): void => onTouchEnd(page, event);
    const cancel = (): void => onTouchCancel();
    page.addEventListener("touchstart", start, { capture, passive: true });
    page.addEventListener("touchmove", move, { capture, passive: false });
    page.addEventListener("touchend", end, { capture, passive: true });
    page.addEventListener("touchcancel", cancel, { capture, passive: true });
    pages.set(page, options);
    return () => {
      page.removeEventListener("touchstart", start, capture);
      page.removeEventListener("touchmove", move, capture);
      page.removeEventListener("touchend", end, capture);
      page.removeEventListener("touchcancel", cancel, capture);
      if (!pages.has(page)) return;
      const wasCommitSettle = state.kind === "settle" && state.commit;
      const from = state.kind === "settle" ? state.move.from : null;
      const getter = pages.get(page);
      pages.delete(page);
      if (state.kind === "peek" && state.page === page) toRest(state.entrance);
      else if (state.kind === "drag" && state.move.page === page) toRest(state.move.entrance);
      else if (state.kind === "settle" && state.move.page === page) {
        if (wasCommitSettle && from !== null && location.hash === from && getter) finishSettle(getter);
        else toRest(state.move.entrance);
      }
    };
  };

  return {
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot(): PageStackView {
      return view;
    },
    setDestinations(resolve: (direction: PageDirection) => string | null): void {
      resolver = resolve;
    },
    attachPage,
    setUnderlay(element: HTMLElement | null): void {
      if (element === null) {
        if (underlayEl !== null) clearStyles(underlayEl, true);
        underlayEl = null;
        return;
      }
      if (underlayEl !== null && underlayEl !== element) clearStyles(underlayEl, true);
      underlayEl = element;
      if (state.kind === "peek") placeUnderlay("back", state.width, 0, null);
      else if (state.kind === "drag") placeUnderlay(state.move.direction, state.move.width, state.move.x, null);
      else if (state.kind === "settle") {
        placeUnderlay(state.move.direction, state.move.width, state.startX, null);
        void element.getBoundingClientRect();
        placeUnderlay(state.move.direction, state.move.width, state.target, Math.max(80, state.ms - Math.round(performance.now() - state.startedAt)));
      } else if (state.kind === "land") placeUnderlay(state.move.direction, state.move.width, state.move.direction === "back" ? state.move.width : -state.move.width, null);
    },
    back(page: HTMLElement | null): void {
      if ((state.kind !== "rest" && state.kind !== "peek") || page === null || !pages.has(page)) return;
      const opts = (pages.get(page) as () => PageOptions)();
      if (!opts.onBack || isBlocked(location.hash)) return;
      const width = page.clientWidth || window.innerWidth;
      gate(true);
      page.dataset.pageMotion = "back";
      const destination = destOf("back");
      if (destination !== null && !isLive(destination) && view.reveal?.hash !== destination) setView({ ...view, pushing: false, reveal: { hash: destination, direction: "back" } });
      settle({ page, width, direction: "back", from: location.hash, destination, entrance: view.entrance, x: 0 }, true, { commit: "back", direction: "back", offset: 0, velocity: 0, distance: width, durationMs: 0 });
    },
    push(hash: string): void {
      if (hash === location.hash) return;
      toRest(null);
      navigateHash(hash);
      pendingPush = hash;
      setView({ entrance: "push", pushing: true, reveal: null });
      addTimer(setTimeout(() => {
        if (view.pushing) setView({ ...view, pushing: false });
      }, 1000));
    },
    pushEnded(): void {
      if (view.pushing) setView({ ...view, pushing: false });
    },
    routeShown(): void {
      if (pendingPush !== null) {
        if (pendingPush === location.hash) {
          pendingPush = null;
          return;
        }
        pendingPush = null;
      }
      if (state.kind === "land") toRest("slid");
      else if (state.kind === "settle" && state.commit && state.move.destination === location.hash) toRest("slid");
      else toRest(null);
    },
  };
}
