import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import Skeleton from "./Skeleton";
import { Button } from "./button";

describe("Skeleton", () => {
  it("renders skeleton rows and optional root testid", () => {
    const { rerender } = render(<Skeleton testid="skeleton-under-test" />);
    expect(screen.getByTestId("skeleton-under-test")).toHaveAttribute("aria-hidden", "true");
    expect(screen.getAllByTestId("skeleton-row")).toHaveLength(4);
    rerender(<Skeleton />);
    expect(screen.queryByTestId("skeleton-under-test")).not.toBeInTheDocument();
    expect(screen.getAllByTestId("skeleton-row")).toHaveLength(4);
    rerender(<Skeleton rows={6} testid="task-skeleton" />);
    expect(screen.getByTestId("task-skeleton")).toBeInTheDocument();
    expect(screen.getAllByTestId("skeleton-row")).toHaveLength(6);
  });
});

describe("Button", () => {
  it("renders variants, native props, merged classes, and asChild children", () => {
    for (const [variant, expectedClasses] of [
      ["default", "pill is-primary"],
      ["secondary", "pill"],
      ["destructive", "pill is-danger"],
    ] as const) {
      const view = render(<Button variant={variant}>Action</Button>);
      const button = screen.getByRole("button", { name: "Action" });
      for (const className of expectedClasses.split(" ")) {
        expect(button.classList.contains(className)).toBe(true);
      }
      view.unmount();
    }
    const onClick = vi.fn();
    const { rerender } = render(
      <Button type="submit" disabled aria-label="Start task" onClick={onClick}>
        Start
      </Button>,
    );
    const button = screen.getByRole("button", { name: "Start task" });
    expect(button.tagName).toBe("BUTTON");
    expect(button).toHaveAttribute("data-slot", "button");
    expect(button).toHaveAttribute("type", "submit");
    expect(button).toBeDisabled();
    rerender(
      <Button variant="secondary" size="default" className="settings-back" onClick={onClick}>
        Back
      </Button>,
    );
    const secondary = screen.getByRole("button", { name: "Back" });
    expect(secondary).toHaveAttribute("data-variant", "secondary");
    expect(secondary).toHaveAttribute("data-size", "default");
    expect(secondary.classList.contains("pill")).toBe(true);
    expect(secondary.classList.contains("settings-back")).toBe(true);
    rerender(
      <Button type="submit" aria-label="Start task" onClick={onClick}>
        Start
      </Button>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Start task" }));
    expect(onClick).toHaveBeenCalledOnce();
    render(
      <Button variant="default" asChild>
        <a href="/tasks">Tasks</a>
      </Button>,
    );
    const link = screen.getByRole("link", { name: "Tasks" });
    expect(link.tagName).toBe("A");
    expect(link).toHaveAttribute("data-slot", "button");
    expect(link.classList.contains("pill")).toBe(true);
    expect(link.classList.contains("is-primary")).toBe(true);
  });
});