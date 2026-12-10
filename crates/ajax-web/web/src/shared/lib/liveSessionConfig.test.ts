import { describe, expect, it } from "vitest";
import { parseLiveAvailableCommands } from "./liveSessionCommands";
import { buildElicitationContent, isElicitationValid, parseElicitationFormSchema } from "./liveSessionElicitation";
import {
  imageSource,
  parseOutputContentBlock,
  parseToolContent,
  resourceLabel,
} from "./liveSessionOutputContent";
import { parseLivePromptCapabilities } from "./liveSessionPromptCapabilities";
import {
  encodeDesiredPinWithLiveSelection,
  modelLiveOption,
  parseLiveConfigOptions,
  thoughtLevelLiveOption,
} from "./liveSessionConfig";

const PARAMETERIZED = [
  {
    id: "model",
    category: "model",
    name: "model",
    type: "select" as const,
    currentValue: "grok-4.6",
    choices: [
      { value: "grok-4.6", name: "Grok 4.6" },
      { value: "composer-2.5", name: "Composer 2.5" },
    ],
  },
  {
    id: "reasoning",
    category: "thought_level",
    name: "reasoning",
    type: "select" as const,
    currentValue: "high",
    choices: [
      { value: "high", name: "High" },
      { value: "low", name: "Low" },
    ],
  },
  { id: "fast", category: "model_config", name: "fast", type: "boolean" as const, currentValue: false, choices: [] },
];

describe("liveSession imports", () => {
  it("parses live session helper payloads and config (#1010 #1014 #1636)", () => {
    for (const [input, expected] of [
      [
        [
          { name: "web", description: "Query the web", inputHint: "query" },
          { name: "help", description: "Show help" },
        ],
        [
          { name: "web", description: "Query the web", inputHint: "query" },
          { name: "help", description: "Show help" },
        ],
      ],
      [[], []],
    ] as const) {
      expect(parseLiveAvailableCommands(input)).toEqual(expected);
    }
    expect(parseLiveAvailableCommands([{ name: "web" }])).toBeUndefined();
    for (const [input, expected] of [
      [{ image: true, embeddedContext: true }, { image: true, embeddedContext: true }],
      [{}, { image: false, embeddedContext: false }],
    ] as const) {
      expect(parseLivePromptCapabilities(input)).toEqual(expected);
    }
    for (const [input, expected] of [
      [
        { type: "image", mimeType: "image/png", uri: "https://example.com/a.png" },
        { type: "image", mimeType: "image/png", uri: "https://example.com/a.png" },
      ],
      [
        { type: "resource_link", name: "README.md", uri: "file:///README.md" },
        { type: "resource_link", name: "README.md", uri: "file:///README.md" },
      ],
    ] as const) {
      expect(parseOutputContentBlock(input)).toEqual(expected);
    }
    for (const [block, expected] of [
      [
        { type: "image" as const, mimeType: "image/png", uri: "https://example.com/a.png" },
        "https://example.com/a.png",
      ],
      [
        { type: "image" as const, mimeType: "image/png", data: "aGVsbG8=" },
        "data:image/png;base64,aGVsbG8=",
      ],
    ] as const) {
      expect(imageSource(block)).toBe(expected);
    }
    expect(parseToolContent({ type: "terminal", terminalId: "term-1" })).toBeNull();
    expect(
      resourceLabel({
        type: "resource_link",
        name: "README.md",
        uri: "file:///README.md",
        title: "Project readme",
      }),
    ).toBe("Project readme");
    const fields = parseElicitationFormSchema({
      type: "object",
      properties: {
        target: { type: "string", title: "Target", enum: ["staging", "production"] },
        confirmed: { type: "boolean", title: "Confirmed" },
        replicas: { type: "number", title: "Replicas", minimum: 1, maximum: 5 },
        env: { type: "string", description: "Deployment environment" },
        region: { type: "string" },
      },
      required: ["target"],
    });
    expect(fields).toEqual([
      expect.objectContaining({ name: "target", kind: "enum", required: true }),
      expect.objectContaining({ name: "confirmed", kind: "boolean", required: false }),
      expect.objectContaining({ name: "replicas", kind: "number", required: false }),
      expect.objectContaining({ name: "env", title: "Deployment environment" }),
      expect.objectContaining({ name: "region", title: "region" }),
    ]);
    expect(isElicitationValid(fields, { name: "", target: "" })).toBe(false);
    expect(isElicitationValid(fields, { name: "Matt", target: "staging" })).toBe(true);
    expect(buildElicitationContent(fields, { name: "", target: "" })).toEqual({});
    expect(parseLiveConfigOptions([{ id: "model" }])).toBeUndefined();
    const options = parseLiveConfigOptions(PARAMETERIZED);
    expect(options).toHaveLength(3);
    expect(modelLiveOption(options!)).toMatchObject({ id: "model" });
    const effort = { ...PARAMETERIZED[1]!, id: "effort" };
    expect(thoughtLevelLiveOption([PARAMETERIZED[1]!, effort])).toMatchObject({ id: "effort" });
    expect(
      encodeDesiredPinWithLiveSelection(PARAMETERIZED, {
        model: "composer-2.5",
        thoughtLevel: "low",
        fast: true,
      }),
    ).toBe("composer-2.5|reasoning=low|fast=true");
    expect(
      encodeDesiredPinWithLiveSelection(
        [
          PARAMETERIZED[0]!,
          PARAMETERIZED[1]!,
          {
            id: "fast",
            category: "model_config",
            name: "fast",
            type: "select",
            currentValue: "false",
            choices: [
              { value: "false", name: "Off" },
              { value: "true", name: "Fast" },
            ],
          },
        ],
        { fast: true },
      ),
    ).toBe("grok-4.6|reasoning=high|fast=true");
  });
});