import { useCallback, type ReactNode } from "react";
import type { Route } from "@/shared/lib/routes";
import { usePageStack } from "@/shared/navigation/usePageStack";

type SurfaceName = "task" | "session" | "diff";

export default function WorkspaceStack({
  handle,
  route,
  reveal,
  surfaces,
}: {
  handle: string;
  route: Route;
  reveal: Route | null;
  surfaces: { task: ReactNode; session: ReactNode | null; diff: ReactNode };
}) {
  const stack = usePageStack();

  const placeRevealed = useCallback(
    (element: HTMLElement | null) => {
      if (!element) return undefined;
      const parent = element.parentElement;
      if (parent) {
        element.style.top = `${parent.scrollTop}px`;
        element.style.height = `${parent.clientHeight}px`;
      }
      stack.setUnderlay(element);
      return () => {
        stack.setUnderlay(null);
        element.style.top = "";
        element.style.height = "";
      };
    },
    [stack],
  );

  const entries: { name: SurfaceName; content: ReactNode }[] = [
    { name: "task", content: surfaces.task },
    ...(surfaces.session !== null ? [{ name: "session" as const, content: surfaces.session }] : []),
    { name: "diff", content: surfaces.diff },
  ];

  return (
    <>
      {entries.map(({ name, content }) => {
        const current =
          route.kind === name && (name !== "session" || Boolean(route.handle));
        const revealed =
          !current &&
          reveal !== null &&
          reveal.kind === name &&
          reveal.handle === handle;
        if (!current && !revealed) return null;
        return (
          <div
            key={`${name}-${handle}`}
            className={revealed ? "page-pane is-revealed" : "page-pane"}
            data-surface={name}
            ref={revealed ? placeRevealed : undefined}
            inert={revealed}
            aria-hidden={revealed || undefined}
          >
            {content}
          </div>
        );
      })}
    </>
  );
}
