import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { BrowserTaskCard } from "@/shared/lib/types";

const FLIP_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";
const FLIP_DURATION_MS = 180;

export interface LeavingRow {
  card: BrowserTaskCard;
  index: number;
}

interface PrevSnapshot {
  handles: string[];
  cards: BrowserTaskCard[];
  rects: Map<string, number>;
}

function reducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function wrapEl(list: HTMLElement, handle: string): Element | null {
  return list.querySelector(`[data-testid="task-row-wrap-${handle}"]`);
}

function measureTops(list: HTMLElement): Map<string, number> {
  const rects = new Map<string, number>();
  list.querySelectorAll<HTMLElement>(".task-row-wrap").forEach((el) => {
    const handle = el.getAttribute("data-handle");
    if (handle) rects.set(handle, el.getBoundingClientRect().top);
  });
  return rects;
}

function animateIn(el: Element) {
  if (typeof el.animate !== "function") return;
  el.animate(
    [
      { opacity: 0, transform: "translateY(10px)" },
      { opacity: 1, transform: "translateY(0px)" },
    ],
    { duration: FLIP_DURATION_MS, easing: FLIP_EASING },
  );
}

function animateFlip(el: Element, dy: number) {
  if (typeof el.animate !== "function") return;
  el.animate(
    [{ transform: `translateY(${dy}px)` }, { transform: "translateY(0px)" }],
    { duration: FLIP_DURATION_MS, easing: FLIP_EASING },
  );
}

function flipSurvivors(
  list: HTMLElement,
  handles: string[],
  skip: Set<string>,
  prevRects: Map<string, number>,
) {
  const newRects = measureTops(list);
  for (const handle of handles) {
    if (skip.has(handle)) continue;
    const oldTop = prevRects.get(handle);
    const newTop = newRects.get(handle);
    if (oldTop === undefined || newTop === undefined) continue;
    const dy = oldTop - newTop;
    if (Math.abs(dy) < 1) continue;
    const el = wrapEl(list, handle);
    if (!el || el.classList.contains("is-dragging")) continue;
    animateFlip(el, dy);
  }
}

export function useRowFlip(
  listRef: RefObject<HTMLElement | null>,
  calm: BrowserTaskCard[],
) {
  const [leaving, setLeaving] = useState<LeavingRow[]>([]);
  const prevRef = useRef<PrevSnapshot | null>(null);
  const lastLeavingHandlesRef = useRef<Set<string>>(new Set());
  const animatedLeavingRef = useRef<Set<string>>(new Set());

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const handles = calm.map((card) => card.qualified_handle);
    const prev = prevRef.current;

    if (prev) {
      const prevHandles = prev.handles;
      const calmChanged =
        prevHandles.length !== handles.length || prevHandles.some((handle, i) => handle !== handles[i]);
      const reduced = reducedMotion();

      if (calmChanged) {
        setLeaving((prevLeaving) => {
          const kept = prevLeaving.filter((row) => !handles.includes(row.card.qualified_handle));
          if (reduced) {
            return kept.length === prevLeaving.length ? prevLeaving : kept;
          }
          const removedCards = prev.cards.filter((card) => !handles.includes(card.qualified_handle));
          const newRows = removedCards
            .filter((card) => !kept.some((row) => row.card.qualified_handle === card.qualified_handle))
            .map((card) => ({
              card,
              index: prev.cards.indexOf(card),
            }));
          if (newRows.length === 0 && kept.length === prevLeaving.length) return prevLeaving;
          return [...kept, ...newRows];
        });

        if (!reduced) {
          const added = handles.filter((handle) => !prevHandles.includes(handle));
          for (const handle of added) {
            const el = wrapEl(list, handle);
            if (el) animateIn(el);
          }
          flipSurvivors(list, handles, new Set(added), prev.rects);
        }
      }

      const prevLeaving = lastLeavingHandlesRef.current;
      const leavingNow = new Set(leaving.map((row) => row.card.qualified_handle));
      const justLeft = [...prevLeaving].filter((handle) => !leavingNow.has(handle));
      if (justLeft.length > 0 && !reducedMotion()) {
        flipSurvivors(list, handles, new Set(), prev.rects);
      }
      lastLeavingHandlesRef.current = leavingNow;
    }

    prevRef.current = { handles, cards: calm, rects: measureTops(list) };
  }, [calm, leaving, listRef]);

  useLayoutEffect(() => {
    if (leaving.length === 0) return;
    const list = listRef.current;
    if (!list) return;
    if (reducedMotion()) {
      setLeaving([]);
      return;
    }
    for (const row of leaving) {
      const handle = row.card.qualified_handle;
      if (animatedLeavingRef.current.has(handle)) continue;
      const el = wrapEl(list, handle);
      if (!el || typeof (el as HTMLElement).animate !== "function") {
        animatedLeavingRef.current.delete(handle);
        setLeaving((prevLeaving) => prevLeaving.filter((item) => item.card.qualified_handle !== handle));
        continue;
      }
      animatedLeavingRef.current.add(handle);
      const animation = (el as HTMLElement).animate(
        [
          { opacity: 1, transform: "translateY(0px)" },
          { opacity: 0, transform: "translateY(-10px)" },
        ],
        { duration: FLIP_DURATION_MS, easing: FLIP_EASING },
      );
      animation.onfinish = () => {
        animatedLeavingRef.current.delete(handle);
        setLeaving((prevLeaving) => prevLeaving.filter((item) => item.card.qualified_handle !== handle));
      };
    }
  }, [leaving, listRef]);

  const isLeaving = useCallback(
    (handle: string) => leaving.some((row) => row.card.qualified_handle === handle),
    [leaving],
  );

  return { leaving, isLeaving };
}
