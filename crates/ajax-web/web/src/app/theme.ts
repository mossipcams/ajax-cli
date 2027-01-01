import { colorsTuple, createTheme, defaultVariantColorsResolver } from "@mantine/core";

export const theme = createTheme({
  primaryColor: "ink",
  defaultRadius: "sm",
  cursorType: "pointer",
  respectReducedMotion: true,
  fontFamily: "inherit",
  fontFamilyMonospace: "var(--mono)",
  headings: { fontFamily: "inherit", fontWeight: "600" },
  white: "var(--ink)",
  black: "var(--paper)",
  radius: { sm: "var(--radius-sm)", md: "var(--radius)" },
  fontSizes: {
    xs: "var(--text-label)",
    sm: "var(--text-body-sm)",
    md: "var(--text-body)",
    lg: "var(--text-title)",
    xl: "var(--text-display)",
  },
  spacing: {
    xs: "var(--space-2)",
    sm: "var(--space-3)",
    md: "var(--space-4)",
    lg: "var(--space-5)",
    xl: "var(--space-6)",
  },
  colors: {
    dark: [
      "var(--ink)",
      "var(--ink-soft)",
      "var(--ink-muted)",
      "var(--ink-faint)",
      "var(--rule-strong)",
      "var(--paper-high)",
      "var(--paper-raised)",
      "var(--paper)",
      "var(--paper-tint)",
      "var(--paper-tint)",
    ],
    ink: colorsTuple("var(--ink)"),
    accent: colorsTuple("var(--accent)"),
    warn: colorsTuple("var(--warn)"),
    danger: colorsTuple("var(--danger)"),
    ok: colorsTuple("var(--ok)"),
  },
  variantColorResolver: (input) => {
    const resolved = defaultVariantColorsResolver(input);
    return input.variant === "filled" ? { ...resolved, color: "var(--paper)" } : resolved;
  },
});
