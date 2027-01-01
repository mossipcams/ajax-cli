# Mantine dashboard cards

Request: after #1923 the dashboard looked unchanged. Matt agreed to a version that visibly uses Mantine.

## Scope

- One bordered `Paper` card per task, status as a `Badge`, row actions in a `Menu`, `SegmentedControl` filter (All, Needs you, Running), gear `ActionIcon` for Settings
- Keep: swipe to Drop, confirm steps, ordering, no group headings, routes, polling

## Decisions

- Badges carry status colour; buttons are neutral with a border, so they never look alike.
- The card shows one action; the menu holds all of them, including Drop. Create PR and Merge PR stay off the dashboard.
- Needs you uses core's `attention` band. The filter is hidden below two tasks.
- The header's counts are visually hidden on the dashboard while the filter shows them.

## Tasks

- [x] Prototype and screenshots
- [x] Code, tests, docs
- [x] Full gate and PR

## Validation

Web check, lint, dead-code and build checks pass. Web unit tests, `ajax-web` Rust tests, and the desktop Chromium visual, smoke and action tests pass. The mobile WebKit suite passes except `session-chat-regression.test.ts:344`, which fails as often on main (20 of 60 runs) as here (21 of 60). Not checked on a phone.
