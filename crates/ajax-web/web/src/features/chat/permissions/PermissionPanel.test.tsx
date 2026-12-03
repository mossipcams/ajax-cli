import { describe, it, expect, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import PermissionPanel from "./PermissionPanel";

describe("PermissionPanel", () => {
  it("renders title and detail", () => {
    render(
      <PermissionPanel
        decision={{ requestId: "1", title: "Run cargo test?", detail: "Needs approval" }}
        connected
        onApprove={vi.fn()}
        onReject={vi.fn()}
      />,
    );
    expect(screen.getByTestId("session-decision")).toHaveTextContent("Run cargo test?");
    expect(screen.getByTestId("session-decision")).toHaveTextContent("Needs approval");
  });

  it("disables controls while disconnected", () => {
    render(
      <PermissionPanel
        decision={{ requestId: "1", title: "Run?", detail: "" }}
        connected={false}
        onApprove={vi.fn()}
        onReject={vi.fn()}
      />,
    );
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Reject" })).toBeDisabled();
  });

  it("calls approve and reject handlers", () => {
    const onApprove = vi.fn();
    const onReject = vi.fn();
    render(
      <PermissionPanel
        decision={{ requestId: "1", title: "Run?", detail: "" }}
        connected
        onApprove={onApprove}
        onReject={onReject}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    fireEvent.click(screen.getByRole("button", { name: "Reject" }));
    expect(onApprove).toHaveBeenCalledOnce();
    expect(onReject).toHaveBeenCalledOnce();
  });

  it("renders browser help labels for ajax-browser requests", () => {
    render(
      <PermissionPanel
        decision={{
          requestId: "ajax-browser:help:1",
          title: "Help in the browser",
          detail: "I need you to click the submit button",
        }}
        connected
        onApprove={vi.fn()}
        onReject={vi.fn()}
      />,
    );
    expect(screen.getByRole("button", { name: "Open browser" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Not now" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Reject" })).toBeNull();
  });

  it("Open browser calls approve then onOpenBrowser", () => {
    const onApprove = vi.fn();
    const onOpenBrowser = vi.fn();
    const callOrder: string[] = [];
    onApprove.mockImplementation(() => callOrder.push("approve"));
    onOpenBrowser.mockImplementation(() => callOrder.push("openBrowser"));
    render(
      <PermissionPanel
        decision={{
          requestId: "ajax-browser:help:1",
          title: "Help in the browser",
          detail: "Click submit",
        }}
        connected
        onApprove={onApprove}
        onReject={vi.fn()}
        onOpenBrowser={onOpenBrowser}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Open browser" }));
    expect(onApprove).toHaveBeenCalledOnce();
    expect(onOpenBrowser).toHaveBeenCalledOnce();
    expect(callOrder).toEqual(["approve", "openBrowser"]);
  });

  it("Not now calls reject for browser help", () => {
    const onReject = vi.fn();
    render(
      <PermissionPanel
        decision={{
          requestId: "ajax-browser:help:1",
          title: "Help in the browser",
          detail: "Click submit",
        }}
        connected
        onApprove={vi.fn()}
        onReject={onReject}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Not now" }));
    expect(onReject).toHaveBeenCalledOnce();
  });
});
