import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import FullscreenLayer from "@/shared/ui/FullscreenLayer";
import { Button } from "@/shared/ui/button";

export default function BrowserFrameViewer({
  open,
  frameUrl,
  alt,
  onClose,
  onOpenLiveView,
}: {
  open: boolean;
  frameUrl: string;
  alt: string;
  onClose: () => void;
  onOpenLiveView: () => void;
}) {
  const closeRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    closeRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;

  return createPortal(
    <FullscreenLayer zIndex={60}>
      <div
        className="browser-frame-viewer"
        data-testid="browser-frame-viewer"
        role="dialog"
        aria-modal="true"
        aria-label={alt}
      >
        <div className="browser-frame-viewer-toolbar">
          <Button
            ref={closeRef}
            type="button"
            variant="secondary"
            className="browser-frame-viewer-close"
            data-testid="browser-frame-viewer-close"
            onClick={onClose}
          >
            Close
          </Button>
          <Button
            type="button"
            className="browser-frame-viewer-live"
            data-testid="browser-frame-viewer-live"
            onClick={onOpenLiveView}
          >
            Open live view
          </Button>
        </div>
        <div className="browser-frame-viewer-stage">
          <img
            className="browser-frame-viewer-image"
            data-testid="browser-frame-viewer-image"
            src={frameUrl}
            alt={alt}
          />
        </div>
      </div>
    </FullscreenLayer>,
    document.body,
  );
}
