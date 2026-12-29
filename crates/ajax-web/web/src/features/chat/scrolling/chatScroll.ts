import { transcriptAtLiveEdge } from "@/shared/lib/sessionViewport";
import { anchorDrift, pickAnchor, placeDrift, savePlace, type ReadingAnchor, type SavedPlace } from "./readingAnchor";

export const HISTORY_COOLDOWN_MS = 500;

interface EarlierHistory {
  hasEarlier: boolean;
  loadEarlier: () => void;
  generation: number;
}

interface ChatScroll {
  subscribe(listener: () => void): () => void;
  atLatest(): boolean;
  attach(thread: HTMLElement, inner: HTMLElement, key: string): () => void;
  settle(): void;
  toLatest(): void;
  setKeyboardOpen(open: boolean): void;
  setHistory(history: EarlierHistory | null): void;
}

const places = new Map<string, SavedPlace>();

export function forgetPlacesForTests(): void {
  places.clear();
}

export function createChatScroll(): ChatScroll {
  const listeners = new Set<() => void>();
  let thread: HTMLElement | null = null;
  let currentKey = "";
  let anchor: ReadingAnchor | null = null;
  let lastTop = 0;
  let latest = true;
  let pending: SavedPlace | null = null;
  let keyboardOpen = false;
  let keyboardSettlesUntil = 0;
  let held = false;
  let activeUntil = 0;
  let history: EarlierHistory | null = null;
  let armed = true;
  let filledGeneration: number | null = null;
  let lastLoadAt: number | null = null;
  let mutationObserver: MutationObserver | null = null;
  let resizeObservers: ResizeObserver[] = [];
  let detachFn: (() => void) | null = null;

  function max(): number {
    return thread ? Math.max(0, thread.scrollHeight - thread.clientHeight) : 0;
  }

  function clampTop(value: number): number {
    const clamped = Math.min(0, Math.max(-max(), value));
    return clamped === 0 ? 0 : clamped;
  }

  function position(): number {
    return thread ? clampTop(thread.scrollTop) : 0;
  }

  function gestureActive(): boolean {
    return held || Date.now() < activeUntil;
  }

  function needsGesture(): boolean {
    return keyboardOpen || Date.now() < keyboardSettlesUntil;
  }

  function setLatest(value: boolean): void {
    if (latest === value) {
      return;
    }
    latest = value;
    for (const listener of Array.from(listeners)) {
      listener();
    }
  }

  function readerMoved(): number {
    if (needsGesture() && !gestureActive()) {
      return 0;
    }
    return position() - clampTop(lastTop);
  }

  function capture(): void {
    if (!thread || !currentKey) {
      return;
    }
    const picked = pickAnchor(thread);
    anchor = picked;
    if (picked) {
      places.set(currentKey, savePlace(thread, picked));
    }
  }

  function hold(moved: number): void {
    if (!thread) {
      return;
    }
    if (Math.abs(thread.scrollTop - position()) > 1) {
      return;
    }
    const drift = anchor ? anchorDrift(thread, anchor) : null;
    let recapture = false;
    if (drift !== null) {
      const shift = drift + moved;
      if (Math.abs(shift) >= 1) {
        const wanted = position() + shift;
        thread.scrollTop = wanted;
        if (Math.abs(position() - wanted) > 1) {
          recapture = true;
        }
      }
    }
    if (moved !== 0 || drift === null || recapture || (anchor !== null && !thread.contains(anchor.block))) {
      capture();
    }
    lastTop = position();
  }

  function pin(): void {
    if (!thread) {
      return;
    }
    for (let attempt = 0; attempt < 3 && thread.scrollTop !== 0; attempt++) {
      thread.scrollTop = 0;
    }
    lastTop = position();
  }

  function fill(): void {
    if (!thread || !history || !history.hasEarlier) {
      return;
    }
    if (thread.clientHeight <= 0 || thread.scrollHeight > thread.clientHeight) {
      return;
    }
    if (filledGeneration === history.generation) {
      return;
    }
    filledGeneration = history.generation;
    history.loadEarlier();
  }

  function autoload(): void {
    if (!thread || !history || !history.hasEarlier) {
      return;
    }
    if (thread.scrollHeight <= thread.clientHeight) {
      return;
    }
    const toOldest = max() + position();
    if (toOldest > 200) {
      armed = true;
      return;
    }
    if (!armed) {
      return;
    }
    if (lastLoadAt !== null && Date.now() - lastLoadAt < HISTORY_COOLDOWN_MS) {
      return;
    }
    armed = false;
    lastLoadAt = Date.now();
    history.loadEarlier();
  }

  function settle(): void {
    if (!thread || thread.clientHeight <= 0) {
      return;
    }
    if (pending) {
      const drift = placeDrift(thread, pending);
      if (drift !== null) {
        thread.scrollTop = position() + drift;
        pending = null;
        if (!transcriptAtLiveEdge(thread)) {
          setLatest(false);
          capture();
          lastTop = position();
        }
        fill();
        return;
      }
    }
    if (latest && gestureActive() && position() < 0) {
      follow(readerMoved());
    } else if (latest) {
      pin();
    } else {
      hold(readerMoved());
    }
    fill();
  }

  function follow(moved: number): void {
    if (!thread) {
      return;
    }
    if (moved !== 0) {
      pending = null;
    }
    const here = position();
    if (transcriptAtLiveEdge(thread)) {
      anchor = null;
      if (!pending) {
        places.delete(currentKey);
      }
      setLatest(true);
      lastTop = here;
    } else {
      if (latest) {
        setLatest(false);
        anchor = null;
      }
      hold(moved);
    }
  }

  function onScroll(): void {
    if (!thread || thread.clientHeight <= 0) {
      return;
    }
    if (needsGesture() && !gestureActive()) {
      settle();
      return;
    }
    const moved = readerMoved();
    if (gestureActive()) {
      activeUntil = Date.now() + 300;
    }
    follow(moved);
    autoload();
  }

  function onTouchStart(): void {
    held = true;
  }

  function onTouchEnd(): void {
    held = false;
    activeUntil = Date.now() + 300;
  }

  function onPointerDown(event: Event): void {
    const pointerEvent = event as PointerEvent;
    if (pointerEvent.pointerType === "touch") {
      return;
    }
    if (pointerEvent.isPrimary === false) {
      return;
    }
    held = true;
  }

  function onPointerEnd(event: Event): void {
    const pointerEvent = event as PointerEvent;
    if (pointerEvent.pointerType === "touch") {
      return;
    }
    if (pointerEvent.isPrimary === false) {
      return;
    }
    held = false;
    activeUntil = Date.now() + 300;
  }

  function onGesturePing(): void {
    activeUntil = Date.now() + 300;
  }

  function detach(): void {
    if (detachFn) {
      const run = detachFn;
      detachFn = null;
      run();
    }
  }

  function attach(threadEl: HTMLElement, inner: HTMLElement, key: string): () => void {
    detach();
    thread = threadEl;
    currentKey = key;
    anchor = null;
    setLatest(true);
    armed = true;
    filledGeneration = null;
    lastLoadAt = null;
    held = false;
    activeUntil = 0;
    pending = null;
    if (places.has(key) && threadEl.clientHeight > 0) {
      pending = { ...places.get(key)! };
    }
    settle();
    if (threadEl.clientHeight === 0) {
      threadEl.scrollTop = 0;
    }
    const handlers: Array<[target: EventTarget, type: string, listener: EventListener, options?: AddEventListenerOptions]> = [
      [threadEl, "scroll", onScroll, { passive: true }],
      [threadEl, "touchstart", onTouchStart, { passive: true }],
      [threadEl, "touchend", onTouchEnd, { passive: true }],
      [threadEl, "touchcancel", onTouchEnd, { passive: true }],
      [threadEl, "pointerdown", onPointerDown],
      [window, "pointerup", onPointerEnd],
      [window, "pointercancel", onPointerEnd],
      [threadEl, "wheel", onGesturePing, { passive: true }],
      [threadEl, "keydown", onGesturePing],
    ];
    for (const [target, type, listener, options] of handlers) {
      target.addEventListener(type, listener, options);
    }
    if (typeof MutationObserver !== "undefined") {
      mutationObserver = new MutationObserver(() => settle());
      mutationObserver.observe(inner, { childList: true, subtree: true, characterData: true });
    }
    if (typeof ResizeObserver !== "undefined") {
      const threadResize = new ResizeObserver(() => settle());
      threadResize.observe(threadEl);
      const innerResize = new ResizeObserver(() => settle());
      innerResize.observe(inner);
      resizeObservers = [threadResize, innerResize];
    }
    detachFn = () => {
      if (mutationObserver) {
        mutationObserver.disconnect();
        mutationObserver = null;
      }
      for (const observer of resizeObservers) {
        observer.disconnect();
      }
      resizeObservers = [];
      for (const [target, type, listener] of handlers) {
        target.removeEventListener(type, listener);
      }
      thread = null;
    };
    return detachFn;
  }

  return {
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    atLatest(): boolean {
      return latest;
    },
    attach,
    settle,
    toLatest(): void {
      pending = null;
      anchor = null;
      places.delete(currentKey);
      setLatest(true);
      pin();
    },
    setKeyboardOpen(open: boolean): void {
      if (open === keyboardOpen) {
        return;
      }
      keyboardOpen = open;
      keyboardSettlesUntil = Date.now() + 300;
      settle();
    },
    setHistory(next: EarlierHistory | null): void {
      history = next;
    },
  };
}
