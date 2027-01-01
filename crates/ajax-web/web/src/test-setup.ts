import "@testing-library/jest-dom/vitest";

if (!window.matchMedia) Reflect.deleteProperty(window, "matchMedia");

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};
