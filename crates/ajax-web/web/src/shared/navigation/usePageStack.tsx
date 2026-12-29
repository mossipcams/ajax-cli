import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
  type RefObject,
} from "react";
import {
  createPageStack,
  type PageOptions,
  type PageStack,
  type PageStackView,
} from "./pageStack";

const PageStackContext = createContext<PageStack | null>(null);

export function PageStackProvider({ children }: { children: ReactNode }) {
  const [stack] = useState<PageStack>(() => createPageStack());
  return <PageStackContext.Provider value={stack}>{children}</PageStackContext.Provider>;
}

export function usePageStack(): PageStack {
  const contextStack = useContext(PageStackContext);
  const [privateStack] = useState<PageStack>(() => createPageStack());
  return contextStack ?? privateStack;
}

export function usePageStackView(): PageStackView {
  const stack = usePageStack();
  const subscribe = useCallback((listener: () => void) => stack.subscribe(listener), [stack]);
  const getSnapshot = useCallback(() => stack.getSnapshot(), [stack]);
  return useSyncExternalStore(subscribe, getSnapshot);
}

export function usePageSwipe(
  ref: RefObject<HTMLElement | null>,
  options: PageOptions,
): { goBack: () => void } {
  const stack = usePageStack();
  const optionsRef = useRef<PageOptions>(options);
  optionsRef.current = options;

  useEffect(() => {
    if (!ref.current) return undefined;
    return stack.attachPage(ref.current, () => optionsRef.current);
  }, [stack, ref, options.capture]);

  const goBack = useCallback(() => {
    stack.back(ref.current);
  }, [stack, ref]);

  return { goBack };
}
