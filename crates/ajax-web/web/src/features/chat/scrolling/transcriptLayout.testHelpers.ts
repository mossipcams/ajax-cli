import { transcriptAtLiveEdge } from "@/shared/lib/sessionViewport";

export function syncTranscriptLayoutRects(_thread: HTMLDivElement): void {}

export function installTranscriptScrollIntoViewMock(): () => void {
  return () => {};
}

export function expectThreadAtLiveEdge(thread: HTMLDivElement): void {
  expect(transcriptAtLiveEdge(thread)).toBe(true);
}

export function expectThreadAwayFromLiveEdge(thread: HTMLDivElement): void {
  expect(transcriptAtLiveEdge(thread)).toBe(false);
}

export function scrollThreadToHistory(thread: HTMLDivElement, scrollTop: number): void {
  thread.scrollTop = scrollTop;
}

export function stubScrollMetrics(
  thread: HTMLDivElement,
  scrollHeight: number,
  clientHeight: number,
  scrollTop = 0,
): void {
  Object.defineProperty(thread, "scrollHeight", { configurable: true, value: scrollHeight });
  Object.defineProperty(thread, "clientHeight", { configurable: true, value: clientHeight });
  thread.scrollTop = scrollTop;
}

export function liveEdgeScrollTop(_scrollHeight: number, _clientHeight: number): number {
  return 0;
}

export function mockScrollByToAdjustScrollTop(): () => void {
  const previous = HTMLElement.prototype.scrollBy;
  HTMLElement.prototype.scrollBy = function scrollBy(options?: ScrollToOptions | number) {
    const delta =
      typeof options === "number"
        ? options
        : typeof options?.top === "number"
          ? options.top
          : 0;
    if (this.classList.contains("session-thread")) {
      this.scrollTop += delta;
    }
  };
  return () => {
    HTMLElement.prototype.scrollBy = previous;
  };
}
