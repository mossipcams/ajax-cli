import "@testing-library/jest-dom/vitest";

if (!window.matchMedia) Reflect.deleteProperty(window, "matchMedia");
