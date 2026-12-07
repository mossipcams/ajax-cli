import { describe, it, expect } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { useSessionModelNotice, useSessionModelSheet } from "./notice";
describe("session model notice hooks", () => {
  it("tracks dismissable notices and model sheet open state", () => {
    const notice = renderHook(() => useSessionModelNotice());
    expect(notice.result.current.notice).toBeNull();
    act(() => notice.result.current.showNotice("refused"));
    expect(notice.result.current.notice).toBe("refused");
    act(() => notice.result.current.dismissNotice());
    expect(notice.result.current.notice).toBeNull();
    const sheet = renderHook(() => useSessionModelSheet());
    expect(sheet.result.current.modelSheetOpen).toBe(false);
    act(() => sheet.result.current.setModelSheetOpen(true));
    expect(sheet.result.current.modelSheetOpen).toBe(true);
  });
});