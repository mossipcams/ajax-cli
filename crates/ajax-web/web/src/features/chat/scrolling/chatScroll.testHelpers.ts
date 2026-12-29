import { afterEach, beforeEach, vi } from "vitest";
import { forgetPlacesForTests } from "./chatScroll";

const mutationCallbacks: Array<MutationCallback> = [];
const resizeCallbacks: Array<ResizeObserverCallback> = [];
export let mutationDisconnected = 0;
export let resizeDisconnected = 0;

class MockMutationObserver {
  constructor(callback: MutationCallback) {
    mutationCallbacks.push(callback);
  }

  observe(): void {}

  disconnect(): void {
    mutationDisconnected++;
  }
}

class MockResizeObserver {
  constructor(callback: ResizeObserverCallback) {
    resizeCallbacks.push(callback);
  }

  observe(): void {}

  disconnect(): void {
    resizeDisconnected++;
  }
}

function rectFor(el: Element, top: number, height: number): void {
  Object.defineProperty(el, "getBoundingClientRect", {
    configurable: true,
    value: (): DOMRect => ({ top, bottom: top + height, left: 0, right: 300, width: 300, height, x: 0, y: top, toJSON: () => ({}) }),
  });
}

interface Fake {
  thread: HTMLElement;
  inner: HTMLElement;
  heights: Map<HTMLElement, number>;
  state: { top: number; clientHeight: number; scrollTop: number };
  layout: () => void;
  rows: () => HTMLElement[];
  row(id: string): HTMLElement;
  rect(id: string): DOMRect;
  scrollTo(value: number): void;
  fireMutation(): void;
  fireResize(): void;
}

export function makeFake(rowCount = 5, height = 100, clientHeight = 300): Fake {
  const thread = document.createElement("div");
  const inner = document.createElement("div");
  thread.appendChild(inner);
  const heights = new Map<HTMLElement, number>();
  const state = { top: 0, clientHeight, scrollTop: 0 };
  const effectiveHeight = (el: HTMLElement): number => {
    let childTotal = 0;
    let hasChildren = false;
    for (const child of Array.from(el.children) as HTMLElement[]) {
      if (heights.has(child)) {
        hasChildren = true;
        childTotal += heights.get(child)!;
      }
    }
    return hasChildren ? childTotal : (heights.get(el) ?? 0);
  };
  const total = () => (Array.from(inner.children) as HTMLElement[]).reduce((sum, el) => sum + effectiveHeight(el), 0);
  Object.defineProperty(thread, "clientHeight", { configurable: true, get: () => state.clientHeight });
  Object.defineProperty(thread, "scrollHeight", { configurable: true, get: total });
  Object.defineProperty(thread, "scrollTop", {
    configurable: true,
    get: () => state.scrollTop,
    set: (value: number) => {
      state.scrollTop = Math.min(0, Math.max(-Math.max(0, total() - state.clientHeight), value));
      if (typeof layout === "function") {
        layout();
      }
    },
  });
  Object.defineProperty(thread, "getBoundingClientRect", {
    configurable: true,
    value: () => {
      rectFor(thread, state.top, state.clientHeight);
      return thread.getBoundingClientRect();
    },
  });
  const layout = (): void => {
    let prefix = 0;
    for (const el of Array.from(inner.children) as HTMLElement[]) {
      const contentTop = state.top + state.clientHeight - state.scrollTop - total();
      const rowHeight = effectiveHeight(el);
      rectFor(el, contentTop + prefix, rowHeight);
      let childPrefix = contentTop + prefix;
      for (const child of Array.from(el.children) as HTMLElement[]) {
        if (heights.has(child)) {
          rectFor(child, childPrefix, heights.get(child)!);
          childPrefix += heights.get(child)!;
        }
      }
      prefix += rowHeight;
    }
  };
  const addRow = (id: string, at: number, rowHeight: number): HTMLElement => {
    const el = document.createElement("div");
    el.setAttribute("data-row-id", id);
    heights.set(el, rowHeight);
    if (at >= inner.children.length) {
      inner.appendChild(el);
    } else {
      inner.insertBefore(el, inner.children.item(at) as HTMLElement);
    }
    layout();
    return el;
  };
  for (let i = 0; i < rowCount; i++) {
    addRow(`r${i}`, i, height);
  }
  const fake: Fake = {
    layout,
    thread,
    inner,
    heights,
    state,
    rows: () => Array.from(inner.children) as HTMLElement[],
    row(id: string) {
      return Array.from(inner.children).find((el) => el.getAttribute("data-row-id") === id) as HTMLElement;
    },
    rect(id: string) {
      return fake.row(id).getBoundingClientRect();
    },
    scrollTo(value: number) {
      thread.scrollTop = value;
      layout();
      thread.dispatchEvent(new Event("scroll"));
    },
    fireMutation() {
      for (const callback of [...mutationCallbacks]) {
        callback([], {} as MutationObserver);
      }
    },
    fireResize() {
      for (const callback of [...resizeCallbacks]) {
        callback([], {} as ResizeObserver);
      }
    },
  };
  return fake;
}

export function makeRowAt(fake: Fake, id: string, index: number, height: number): HTMLElement {
  const el = document.createElement("div");
  el.setAttribute("data-row-id", id);
  fake.heights.set(el, height);
  if (index >= fake.rows().length) {
    fake.inner.appendChild(el);
  } else {
    fake.inner.insertBefore(el, fake.rows()[index] as HTMLElement);
  }
  fake.layout();
  return el;
}

export function setHeight(fake: Fake, id: string, height: number): void {
  fake.heights.set(fake.row(id), height);
}

export function addChildren(fake: Fake, id: string, childHeights: number[]): void {
  const row = fake.row(id);
  for (const height of childHeights) {
    const child = document.createElement("p");
    fake.heights.set(child, height);
    row.appendChild(child);
  }
  fake.layout();
}

export function childAt(fake: Fake, id: string, index: number): HTMLElement {
  return Array.from(fake.row(id).children)[index] as HTMLElement;
}

export function replaceChild(fake: Fake, id: string, index: number, height: number): HTMLElement {
  const row = fake.row(id);
  const old = childAt(fake, id, index);
  fake.heights.delete(old);
  const child = document.createElement("p");
  fake.heights.set(child, height);
  row.replaceChild(child, old);
  fake.layout();
  return child;
}

export function setChildHeight(fake: Fake, id: string, index: number, height: number): void {
  fake.heights.set(childAt(fake, id, index), height);
}

export function relayout(fake: Fake): void {
  const total = fake.rows().reduce((sum, row) => {
    const children = Array.from(row.children) as HTMLElement[];
    if (children.some((child) => fake.heights.has(child))) {
      return sum + children.filter((child) => fake.heights.has(child)).reduce((inner, child) => inner + fake.heights.get(child)!, 0);
    }
    return sum + (fake.heights.get(row) ?? 0);
  }, 0);
  fake.state.scrollTop = Math.min(0, Math.max(-Math.max(0, total - fake.state.clientHeight), fake.state.scrollTop));
  fake.layout();
}

export function readingSetup(fake: Fake, scroll = -100): number {
  fake.scrollTo(scroll);
  return fake.rect("r1").top;
}

function installChatScrollFakes(): void {
  mutationCallbacks.length = 0;
  resizeCallbacks.length = 0;
  mutationDisconnected = 0;
  resizeDisconnected = 0;
  forgetPlacesForTests();
  vi.stubGlobal("MutationObserver", MockMutationObserver);
  vi.stubGlobal("ResizeObserver", MockResizeObserver);
  vi.useFakeTimers();
  vi.setSystemTime(0);
}

function removeChatScrollFakes(): void {
  vi.unstubAllGlobals();
  vi.useRealTimers();
}

beforeEach(installChatScrollFakes);
afterEach(removeChatScrollFakes);
