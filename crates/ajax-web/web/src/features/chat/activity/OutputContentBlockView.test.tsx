import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import OutputContentBlockView from "./OutputContentBlockView";

describe("OutputContentBlockView", () => {
  it.each([
    {
      name: "image from data uri",
      block: { type: "image" as const, mimeType: "image/png", data: "aGVsbG8=" },
      check: () => expect(screen.getByRole("img")).toHaveAttribute("src", "data:image/png;base64,aGVsbG8="),
    },
    {
      name: "resource link as name and uri",
      block: { type: "resource_link" as const, name: "README.md", uri: "file:///README.md" },
      check: () => {
        const link = screen.getByTestId("session-output-resource-link");
        expect(link).toHaveTextContent("README.md");
        expect(link).toHaveTextContent("file:///README.md");
      },
    },
  ])("renders an $name", ({ block, check }) => {
    render(<OutputContentBlockView block={block} />);
    check();
  });
});