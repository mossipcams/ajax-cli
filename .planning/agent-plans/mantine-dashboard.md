# Mantine dashboard

Request: move the web dashboard to Mantine instead of Konsta UI. Carried over from the Konsta task: use the library's components directly, no wrapper, skip terminal pages.

## Scope

Task list and rows, `ActionBar`, header, bottom bar, connection bar, update banner, empty, loading and error states. `ActionBar` and the header are shared, so chat and terminal pages inherit them.

## Non-goals

- Settings, Diff, Chat, New Task sheet, terminal pages
- Behaviour changes: ordering, swipe to Drop, confirm steps, polling, routes

## Decisions

- `@mantine/core` 9.9.3, imported directly. No component wraps or re-exports a Mantine component.
- One theme file (`src/app/theme.ts`) maps Ajax's existing CSS tokens onto Mantine: colours, 6px radius, type and spacing scales. No colour value is duplicated.
- Current layout and row height stay. The taller Konsta rows cost list space.
- `styles/mantine.css` imports only the component stylesheets in use, before `foundation.css`. Mantine's classes beat our element resets, and our later class rules beat Mantine's.
- Mantine's palette stylesheet is not shipped; the provider emits the variables (`deduplicateCssVariables={false}`).

## Constraints

- No `100vh`; no `backdrop-filter` on the header or bottom bar (#836); Tailwind's default theme stays off
- `App.tsx` stays under 1000 lines (976 now)
- New stylesheets go in `architecture.rs` and `styleSources.ts`
- Existing assertions are not weakened

## Tasks

- [x] 1. Dependency, theme, provider, stylesheet entry, test setup
- [x] 2. `ActionBar` on `Button`
- [x] 3. Task list and rows
- [x] 4. Header, connection bar, update banner, bottom bar, empty and loading states
- [x] 5. Docs, `dist`, stylesheet baseline
- [x] 6. Independent review, before/after screenshots, full gate

## Validation

Passed: web:check, lint, sg, fallow, ci:verify, fmt, clippy (`ajax-web`), 1,915 web unit tests, 1,738 `ajax-web` Rust tests, 31 desktop browser tests. Mobile browser suite: 200 passed, 1 failed; `session-chat-regression:344` fails at a similar rate on the original code (8/25 here, 10/25 original).

Gzipped: app.js 321.9 KB to about 341.7 KB, app.css 20.7 KB to about 21.9 KB.

Found and fixed on the way: inline Mantine props beat page CSS. That made Review unreadable in the task sheet and grew the terminal page's buttons. `light` on a running row also turned Review blue; only waiting and error rows tint now. Filled text colour now lives in the theme, and button height in `.action` CSS.
