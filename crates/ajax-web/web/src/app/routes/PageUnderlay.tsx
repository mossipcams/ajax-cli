import { useCallback, useEffect, useRef, type ReactNode } from "react";
import { usePageStack } from "@/shared/navigation/usePageStack";

export default function PageUnderlay({
  scrollOffset,
  chrome,
  nav,
  pushing,
  onPushEnd,
  children,
}: {
  scrollOffset: number;
  chrome?: ReactNode;
  nav?: ReactNode;
  pushing: boolean;
  onPushEnd: () => void;
  children: ReactNode;
}) {
  const stack = usePageStack();
  const nodeRef = useRef<HTMLElement | null>(null);

  const setRef = useCallback(
    (element: HTMLElement | null) => {
      nodeRef.current = element;
      stack.setUnderlay(element);
    },
    [stack],
  );

  useEffect(() => {
    const element = nodeRef.current;
    if (!element) return undefined;
    const handler = (event: AnimationEvent) => {
      if (!pushing || event.target !== event.currentTarget) return;
      onPushEnd();
    };
    element.addEventListener("animationend", handler);
    return () => {
      element.removeEventListener("animationend", handler);
    };
  }, [pushing, onPushEnd]);

  return (
    <div
      ref={setRef}
      className={pushing ? "page-stack-below is-push" : "page-stack-below"}
      data-testid="page-stack-below"
      inert
      aria-hidden="true"
    >
      <div className="page-stack-below-scrim" data-testid="page-stack-below-scrim" aria-hidden="true" />
      {chrome}
      <div className="page-stack-below-content">
        <div
          className="page-stack-below-scroll"
          style={{ transform: `translate3d(0, ${-scrollOffset}px, 0)` }}
        >
          {children}
        </div>
      </div>
      {nav}
    </div>
  );
}
