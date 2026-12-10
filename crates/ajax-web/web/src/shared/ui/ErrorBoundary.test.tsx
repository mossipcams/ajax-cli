import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ErrorBoundary } from "./ErrorBoundary";
import { IncompatibleResponseError } from "@/shared/lib/contracts";

function Boom({ error }: { error: Error }): never {
  throw error;
}

describe("ErrorBoundary", () => {
  beforeEach(() => {
    vi.spyOn(console, "error").mockImplementation(() => {});
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("renders children when nothing throws", () => {
    render(
      <ErrorBoundary>
        <p>content</p>
      </ErrorBoundary>,
    );
    expect(screen.getByText("content")).toBeInTheDocument();
  });

  it("shows the real message for a render crash, not a server-contract claim", () => {
    render(
      <ErrorBoundary>
        <Boom error={new TypeError("undefined is not an object (evaluating 'x.length')")} />
      </ErrorBoundary>,
    );
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("Something went wrong rendering this view");
    expect(alert).toHaveTextContent("undefined is not an object");
    expect(alert).not.toHaveTextContent("Incompatible server response");
  });

  it("keeps the incompatible wording for a genuine contract failure", () => {
    render(
      <ErrorBoundary>
        <Boom error={new IncompatibleResponseError("detail.status is invalid: nope")} />
      </ErrorBoundary>,
    );
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("Incompatible server response");
    expect(alert).toHaveTextContent("detail.status is invalid: nope");
  });

  it("recovers after retrying a render crash", () => {
    let shouldThrow = true;
    function ThrowUntilRetry() {
      if (shouldThrow) throw new Error("temporary render failure");
      return <p>recovered</p>;
    }
    render(
      <ErrorBoundary>
        <ThrowUntilRetry />
      </ErrorBoundary>,
    );
    shouldThrow = false;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(screen.getByText("recovered")).toBeInTheDocument();
  });

  it("logs the error and component stack for diagnosis", () => {
    const logged = vi.mocked(console.error);
    render(
      <ErrorBoundary>
        <Boom error={new Error("kaboom")} />
      </ErrorBoundary>,
    );
    expect(logged).toHaveBeenCalledWith(
      "[ajax] render crash:",
      expect.objectContaining({ message: "kaboom" }),
      expect.anything(),
    );
  });
});