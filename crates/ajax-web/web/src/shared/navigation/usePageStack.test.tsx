import { useRef } from "react";
import { describe, expect, it, vi, afterEach } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import {
  PageStackProvider,
  usePageStack,
  usePageStackView,
  usePageSwipe,
} from "./usePageStack";
import type { PageOptions, PageStack } from "./pageStack";

let capturedStack: PageStack | null = null;
let attachSpy: ReturnType<typeof vi.spyOn<PageStack, "attachPage">> | null = null;

function CaptureStack() {
  const stack = usePageStack();
  if (!attachSpy) {
    capturedStack = stack;
    attachSpy = vi.spyOn(stack, "attachPage");
  }
  return null;
}

function SwipePage({ options }: { options: PageOptions }) {
  const ref = useRef<HTMLDivElement | null>(null);
  const { goBack } = usePageSwipe(ref, options);
  return (
    <>
      <div ref={ref} data-testid="page" />
      <button type="button" data-testid="go-back" onClick={goBack}>
        back
      </button>
    </>
  );
}

function Harness({ options }: { options: PageOptions }) {
  return (
    <PageStackProvider>
      <CaptureStack />
      <SwipePage options={options} />
    </PageStackProvider>
  );
}

afterEach(() => {
  capturedStack = null;
  attachSpy = null;
  vi.restoreAllMocks();
  window.location.hash = "";
});

describe("usePageSwipe attach", () => {
  it("does not re-attach when options change and runs the latest callback", () => {
    const firstBack = vi.fn();
    const secondBack = vi.fn();
    const firstOptions: PageOptions = { onBack: firstBack };
    const { rerender } = render(<Harness options={firstOptions} />);
    expect(attachSpy).not.toBeNull();
    expect(attachSpy?.mock.calls.length).toBe(1);

    const secondOptions: PageOptions = { onBack: secondBack };
    rerender(<Harness options={secondOptions} />);
    expect(attachSpy?.mock.calls.length).toBe(1);
    const getOptions = attachSpy?.mock.calls[0][1];
    expect(getOptions?.()).toBe(secondOptions);
  });

  it("detaches on unmount", () => {
    const removeSpy = vi.spyOn(HTMLElement.prototype, "removeEventListener");
    const { unmount } = render(<Harness options={{}} />);
    expect(attachSpy?.mock.calls.length).toBe(1);
    unmount();
    const touchStarts = removeSpy.mock.calls.filter(
      (call) => call[0] === "touchstart",
    );
    expect(touchStarts.length).toBeGreaterThan(0);
  });
});

describe("usePageSwipe owner renders", () => {
  it("does not re-render the owner when the stack view changes", () => {
    let ownerRenders = 0;
    let viewRenders = 0;
    function Owner() {
      ownerRenders += 1;
      const ref = useRef<HTMLDivElement | null>(null);
      usePageSwipe(ref, {});
      return <div ref={ref} data-testid="page" />;
    }
    function ViewProbe() {
      viewRenders += 1;
      const stack = usePageStack();
      capturedStack = stack;
      const view = usePageStackView();
      return <div data-testid="pushing">{String(view.pushing)}</div>;
    }
    render(
      <PageStackProvider>
        <Owner />
        <ViewProbe />
      </PageStackProvider>,
    );
    const before = { owner: ownerRenders, probe: viewRenders };
    act(() => {
      capturedStack?.push("#/t/other");
    });
    expect(viewRenders).toBeGreaterThan(before.probe);
    expect(ownerRenders).toBe(before.owner);
    expect(screen.getByTestId("pushing")).toHaveTextContent("true");
  });
});

describe("usePageSwipe without a provider", () => {
  it("goBack works with a private stack", async () => {
    const onBack = vi.fn();
    window.location.hash = "#/t/abc";
    render(<SwipePage options={{ onBack }} />);
    fireEvent.click(screen.getByTestId("go-back"));
    await waitFor(() => {
      expect(onBack).toHaveBeenCalledTimes(1);
    });
  });
});

describe("PageStackProvider", () => {
  it("shares one stack between components", () => {
    const seen: PageStack[] = [];
    function Consumer() {
      seen.push(usePageStack());
      return null;
    }
    render(
      <PageStackProvider>
        <Consumer />
        <Consumer />
      </PageStackProvider>,
    );
    expect(seen.length).toBeGreaterThanOrEqual(2);
    expect(seen[1]).toBe(seen[0]);
  });
});

describe("usePageStack without a provider", () => {
  it("keeps a stable private instance across renders", () => {
    const seen: PageStack[] = [];
    function Consumer({ label }: { label: string }) {
      seen.push(usePageStack());
      return <div>{label}</div>;
    }
    const { rerender } = render(<Consumer label="a" />);
    rerender(<Consumer label="b" />);
    expect(seen[1]).toBe(seen[0]);
  });
});
