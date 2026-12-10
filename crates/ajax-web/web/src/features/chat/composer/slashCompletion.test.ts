import { describe, expect, it } from "vitest";
import { filterAdvertisedCommands, insertSlashCommand, parseSlashPrefix } from "./slashCompletion";
import type { LiveAvailableCommand } from "@/shared/lib/liveSessionCommands";

const commands: LiveAvailableCommand[] = [
  { name: "web", description: "Query the web", inputHint: "query" },
  { name: "help", description: "Show help" },
];

describe("slashCompletion", () => {
  it("parses prefixes, filters commands, and inserts slash text", () => {
    expect(parseSlashPrefix("/we")).toEqual({ prefix: "we" });
    expect(parseSlashPrefix("/web query")).toBeNull();
    expect(parseSlashPrefix("plain")).toBeNull();
    expect(filterAdvertisedCommands(commands, "w")).toEqual([commands[0]]);
    expect(filterAdvertisedCommands(commands, "WEB")).toEqual([commands[0]]);
    expect(filterAdvertisedCommands(commands, "foo")).toEqual([]);
    expect(insertSlashCommand(commands[0]!)).toBe("/web ");
    expect(insertSlashCommand(commands[1]!)).toBe("/help");
  });
});