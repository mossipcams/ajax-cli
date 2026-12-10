import { describe, it, expect } from "vitest";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { render, screen, within } from "@testing-library/react";
import Markdown, { parseBlocks } from "./Markdown";

const markdownCss = readFileSync(join(import.meta.dirname, "../../../styles/chat/markdown.css"), "utf8");
const scrollingCss = readFileSync(join(import.meta.dirname, "../../../styles/chat/scrolling.css"), "utf8");

describe("parseBlocks", () => {
  it("parses fenced code, lists, paragraphs, and edge cases", () => {
    expect(parseBlocks("intro\n\n```rust\nlet x = 1;\n\n// - not a bullet\n```\nafter")).toEqual([
      { kind: "para", text: "intro" },
      { kind: "code", lang: "rust", text: "let x = 1;\n\n// - not a bullet" },
      { kind: "para", text: "after" },
    ]);
    expect(parseBlocks("- one\n- two\n1. first\n2. second")).toEqual([
      { kind: "list", ordered: false, items: [{ text: "one", children: [] }, { text: "two", children: [] }] },
      { kind: "list", ordered: true, items: [{ text: "first", children: [] }, { text: "second", children: [] }] },
    ]);
    expect(parseBlocks("```\nhalf a block")).toEqual([{ kind: "code", lang: "", text: "half a block" }]);
    expect(parseBlocks("one\ntwo\n\nthree")).toEqual([{ kind: "para", text: "one two" }, { kind: "para", text: "three" }]);
    expect(parseBlocks("SaySo trains   operators\non long turns.")).toEqual([
      { kind: "para", text: "SaySo trains   operators on long turns." },
    ]);
    expect(parseBlocks("Run `cargo test    --all` for\nall tests.")).toEqual([
      { kind: "para", text: "Run `cargo test    --all` for all tests." },
    ]);
    expect(parseBlocks("Try:\n   ```js\nlet x = 1;\n   ```\nafter")).toEqual([
      { kind: "para", text: "Try:" },
      { kind: "code", lang: "js", text: "let x = 1;" },
      { kind: "para", text: "after" },
    ]);
    expect(parseBlocks("```c++\nint x;\n```")).toEqual([{ kind: "code", lang: "c++", text: "int x;" }]);
    expect(parseBlocks("```inline``` then text\nmore lines\n\nafter")).toEqual([
      { kind: "para", text: "```inline``` then text more lines" },
      { kind: "para", text: "after" },
    ]);
    expect(parseBlocks("```js title=x\nlet x = 1;\n```")).toEqual([{ kind: "code", lang: "js", text: "let x = 1;" }]);
    expect(parseBlocks("3. third\n4. fourth")).toEqual([
      { kind: "list", ordered: true, start: 3, items: [{ text: "third", children: [] }, { text: "fourth", children: [] }] },
    ]);
  });
});

describe("Markdown", () => {
  it("renders inline formatting, headings, hard-wrapped prose, and inert unsafe text", () => {
    const { unmount: u1 } = render(<Markdown source="Call `reload()` when **ready**." />);
    expect(screen.getByText("reload()").tagName).toBe("CODE");
    expect(screen.getByText("ready").tagName).toBe("STRONG");
    expect(screen.queryByText(/\*\*/)).not.toBeInTheDocument();
    u1();
    const { unmount: u2 } = render(<Markdown source={"## Result\n\n```\nok\n```"} />);
    expect(screen.getByRole("heading", { name: "Result" }).tagName).toBe("H3");
    expect(screen.getByText("ok").tagName).toBe("CODE");
    u2();
    const { unmount: u3 } = render(<Markdown source={"First line of prose\nsecond line of prose"} />);
    expect(screen.getByText("First line of prose second line of prose")).toBeInTheDocument();
    expect(screen.getAllByRole("paragraph")).toHaveLength(1);
    u3();
    const { unmount: u4 } = render(<Markdown source={"<img src=x onerror=alert(1)>"} />);
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeInTheDocument();
    u4();
    const { unmount: u5 } = render(<Markdown source="[bad](javascript:alert(1))" />);
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(screen.getByText(/\[bad\]/)).toBeInTheDocument();
    u5();
    render(<Markdown source={"Run javascript:alert(1) or <img src=x onerror=alert(1)>"} />);
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    expect(screen.getByText(/javascript:alert\(1\) or <img src=x onerror=alert\(1\)>/)).toBeInTheDocument();
  });

  it("renders structure, emphasis, links, and ordered list start values", () => {
    const { unmount: u1 } = render(
      <Markdown
        source={[
          "> Quoted line", "", "| Col A | Col B |", "| --- | --- |", "| one | two |",
          "", "- parent", "  - child", "", "See [docs](https://example.com/docs).",
        ].join("\n")}
      />,
    );
    expect(screen.getByRole("link", { name: "docs" })).toHaveAttribute("href", "https://example.com/docs");
    const quote = screen.getByRole("blockquote");
    expect(quote).toHaveClass("md-quote");
    expect(within(quote).getByText("Quoted line")).toBeInTheDocument();
    const table = screen.getByRole("table");
    expect(table).toHaveClass("md-table");
    expect(within(table).getByRole("columnheader", { name: "Col A" })).toBeInTheDocument();
    expect(within(table).getByRole("cell", { name: "one" })).toBeInTheDocument();
    const [outerList, nestedList] = screen.getAllByRole("list");
    expect(within(outerList).getByText("parent")).toBeInTheDocument();
    expect(within(nestedList).getByText("child")).toBeInTheDocument();
    expect(outerList).toContainElement(nestedList);
    u1();
    const { unmount: u2 } = render(<Markdown source={"*this* and _that_, plus **bold**, `code`, snake_case_name and 2 * 3 * 4"} />);
    expect(screen.getByText("this").tagName).toBe("EM");
    expect(screen.getByText("that").tagName).toBe("EM");
    expect(screen.getByText("bold").tagName).toBe("STRONG");
    expect(screen.getByText("code").tagName).toBe("CODE");
    expect(screen.getByText(/snake_case_name and 2 \* 3 \* 4/)).toBeInTheDocument();
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
    u2();
    const { unmount: u3 } = render(<Markdown source={"* item one"} />);
    expect(screen.getByRole("list")).toHaveTextContent("item one");
    u3();
    const { unmount: u4 } = render(<Markdown source={"*see [the docs](https://example.com/docs) and `npm test`*"} />);
    const em = screen.getByText((_, el) => el?.tagName === "EM");
    expect(within(em).getByRole("link", { name: "the docs" })).toHaveAttribute("href", "https://example.com/docs");
    expect(within(em).getByText("npm test").tagName).toBe("CODE");
    u4();
    const { unmount: u5 } = render(
      <Markdown source={"Docs at https://example.com/docs. Also (https://example.org/a), then http://example.net,"} />,
    );
    expect(screen.getByRole("link", { name: "https://example.com/docs" })).toHaveAttribute("href", "https://example.com/docs");
    expect(screen.getByRole("link", { name: "https://example.org/a" })).toHaveAttribute("href", "https://example.org/a");
    expect(screen.getByRole("link", { name: "http://example.net" })).toHaveAttribute("href", "http://example.net");
    expect(screen.getAllByRole("link")).toHaveLength(3);
    u5();
    const { unmount: u6 } = render(
      <Markdown source={"See https://en.wikipedia.org/wiki/Rust_(programming_language) or (https://example.com/a) here"} />,
    );
    const rust = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
    expect(screen.getByRole("link", { name: rust })).toHaveAttribute("href", rust);
    expect(screen.getByRole("link", { name: "https://example.com/a" })).toHaveAttribute("href", "https://example.com/a");
    expect(screen.getAllByRole("link")).toHaveLength(2);
    u6();
    const { unmount: u7 } = render(<Markdown source={"Read https://x.test/a(b today"} />);
    expect(screen.getByRole("link", { name: "https://x.test/a(b" })).toHaveAttribute("href", "https://x.test/a(b");
    u7();
    const { unmount: u8 } = render(<Markdown source={"3. third\n4. fourth"} />);
    expect(screen.getByRole("list")).toHaveAttribute("start", "3");
    u8();
    render(<Markdown source={"1. first\n2. second"} />);
    expect(screen.getByRole("list")).not.toHaveAttribute("start");
  });
});

describe("markdown layout css", () => {
  it("constrains prose and scroll containers inside the session thread column", () => {
    expect(markdownCss).toMatch(/\.md\s*\{[^}]*min-width:\s*0/);
    expect(markdownCss).toMatch(/\.md-para\s*\{[^}]*overflow-wrap:\s*anywhere/);
    expect(markdownCss).toMatch(/\.md-para\s*\{[^}]*white-space:\s*normal/);
    expect(markdownCss).toMatch(/\.md-block\s*\{[^}]*overflow-x:\s*auto/);
    expect(markdownCss).toMatch(/\.md-table-wrap\s*\{[^}]*overflow-x:\s*auto/);
    expect(markdownCss).toMatch(/\.md-table th,\s*\.md-table td\s*\{[^}]*overflow-wrap:\s*anywhere/);
    expect(markdownCss).not.toMatch(/\.md-table th,\s*\.md-table td\s*\{[^}]*white-space:\s*nowrap/);
    expect(markdownCss).toMatch(/\.md-block\s*\{[^}]*scrollbar-width:\s*thin/);
    expect(markdownCss).toMatch(/\.md-table-wrap\s*\{[^}]*scrollbar-width:\s*thin/);
    expect(scrollingCss).toMatch(/\.session-thread-inner\s*\{[^}]*min-width:\s*0/);
  });
});