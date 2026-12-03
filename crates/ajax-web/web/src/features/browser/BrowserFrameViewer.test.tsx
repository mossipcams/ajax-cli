import { describe, it, expect, vi } from "vitest";
import { render, fireEvent, screen } from "@testing-library/react";
import BrowserFrameViewer from "./BrowserFrameViewer";

describe("BrowserFrameViewer", () => {
  it("dismisses on Escape and Close", () => {
    const onClose = vi.fn();
    const { rerender } = render(
      <BrowserFrameViewer
        open
        frameUrl="/api/tasks/h/browser/frames/1"
        alt="Browser page at example.com"
        onClose={onClose}
        onOpenLiveView={vi.fn()}
      />,
    );

    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();

    onClose.mockClear();
    rerender(
      <BrowserFrameViewer
        open
        frameUrl="/api/tasks/h/browser/frames/1"
        alt="Browser page at example.com"
        onClose={onClose}
        onOpenLiveView={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId("browser-frame-viewer-close"));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("calls onOpenLiveView from the live button", () => {
    const onOpenLiveView = vi.fn();
    render(
      <BrowserFrameViewer
        open
        frameUrl="/api/tasks/h/browser/frames/1"
        alt="Browser page"
        onClose={vi.fn()}
        onOpenLiveView={onOpenLiveView}
      />,
    );

    fireEvent.click(screen.getByTestId("browser-frame-viewer-live"));
    expect(onOpenLiveView).toHaveBeenCalledOnce();
  });

  it("renders nothing when closed", () => {
    const { container } = render(
      <BrowserFrameViewer
        open={false}
        frameUrl="/api/tasks/h/browser/frames/1"
        alt="Browser page"
        onClose={vi.fn()}
        onOpenLiveView={vi.fn()}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("renders through a portal on document.body", () => {
    const { container } = render(
      <BrowserFrameViewer
        open
        frameUrl="/api/tasks/h/browser/frames/1"
        alt="Browser page"
        onClose={vi.fn()}
        onOpenLiveView={vi.fn()}
      />,
    );
    const viewer = screen.getByTestId("browser-frame-viewer");
    expect(viewer).toBeInTheDocument();
    expect(container).not.toContainElement(viewer);
  });
});