import { describe, it, expect, vi, afterEach } from "vitest";
import { rememberSignInReturn, restoreSignInReturn } from "./signInReturn";

const KEY = "ajax.pwa.sign-in-return";

function setLocation(path: string): void {
  window.history.replaceState(null, "", path);
}

function store(hash: unknown, at: number): void {
  localStorage.setItem(KEY, JSON.stringify({ hash, at }));
}

describe("signInReturn", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    localStorage.clear();
    setLocation("/");
  });

  it("restores a remembered route once", () => {
    setLocation("/?next=1");
    rememberSignInReturn("#/tasks/42");
    const replaceState = vi.spyOn(window.history, "replaceState");

    restoreSignInReturn();

    expect(replaceState).toHaveBeenCalledTimes(1);
    expect(replaceState).toHaveBeenCalledWith(null, "", "/?next=1#/tasks/42");
    expect(localStorage.getItem(KEY)).toBeNull();

    restoreSignInReturn();

    expect(replaceState).toHaveBeenCalledTimes(1);
  });

  it("leaves an existing route alone but still clears the key", () => {
    setLocation("/#/existing");
    store("#/remembered", Date.now());
    const replaceState = vi.spyOn(window.history, "replaceState");

    restoreSignInReturn();

    expect(replaceState).not.toHaveBeenCalled();
    expect(localStorage.getItem(KEY)).toBeNull();
  });

  it.each([
    ["expired", JSON.stringify({ hash: "#/old", at: Date.now() - 10 * 60 * 1000 - 1 })],
    ["malformed", "{not json"],
    ["non hash route", JSON.stringify({ hash: "/tasks/1", at: Date.now() })],
    ["hash without slash", JSON.stringify({ hash: "#tasks", at: Date.now() })],
    ["future", JSON.stringify({ hash: "#/future", at: Date.now() + 1000 })],
  ])("ignores %s values and clears the key", (_label, raw) => {
    setLocation("/");
    localStorage.setItem(KEY, raw);
    const replaceState = vi.spyOn(window.history, "replaceState");

    expect(() => restoreSignInReturn()).not.toThrow();

    expect(replaceState).not.toHaveBeenCalled();
    expect(localStorage.getItem(KEY)).toBeNull();
  });

  it('remembering "#/" clears the key', () => {
    store("#/remembered", Date.now());

    rememberSignInReturn("#/");

    expect(localStorage.getItem(KEY)).toBeNull();
  });

  it("a throwing localStorage does not throw", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("storage unavailable");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("storage unavailable");
    });
    vi.spyOn(Storage.prototype, "removeItem").mockImplementation(() => {
      throw new Error("storage unavailable");
    });

    expect(() => rememberSignInReturn("#/tasks/1")).not.toThrow();
    expect(() => restoreSignInReturn()).not.toThrow();
  });
});
