# Frontend UI conventions

## Ownership

- `tokens.css`: colors, typography, spacing, radii and control sizes, including the shared coarse-pointer minimum target.
- `layout.css`: workspace columns, content width and scroll ownership.
- `components/controls.css`: Button / IconButton geometry and variants.
- `components/panels.css`: PaneHeader, FormField, section cards, empty/save/error states.
- `components/tabs.css`: shared Tabs and existing workspace tab styling.
- `components/navigation.css`: rail, mobile navigation and contextual return.
- `features/*.css`: feature content layout only. Stylelint rejects unscoped shared component selectors here.
- `index.css` loads shared and chat styles. Keep the initial chat route independent of configuration, monitoring, task and scheduling styles.
- `configuration.css` groups the shared agent, settings, tools and skills styles. Configuration breakpoints live in `configuration-responsive.css`. Independent pages import their feature sheets at the lazy page entry.
- `responsive.css` owns application breakpoints and chat adaptations. Shared components own their own responsive geometry.

Do not suppress focus outlines with `outline: none` or `0`. Stylelint rejects these values and button height overrides outside control owners. Use the size API; both compact and normal controls include `--minimum-target-size` in their dimensions. Layouts must leave room for that target instead of fixing an icon column to 28px.

Do not append another global override sheet. Change the owner of a rule and remove the obsolete declaration. Legacy `components.css` / `components/application.css` still contain other established widgets; move them with their consumers when changing those widgets.

## Geometry and reuse

| Element | Contract |
| --- | --- |
| Content | `--content-max-width`, centered with stable scrollbar space |
| Page gutter | `--page-inline-padding`; 14px on mobile |
| Page/header gap | `--section-gap`; flex pages declare `--page-flow-gap` to avoid adding it twice |
| Form gap | `--form-gap` |
| Card inset | `--card-padding` |
| Input | `--control-height` (40px) |
| Button | `--button-height` (36px), `size="sm"` (28px), `size="lg"` (44px) |
| Icon button | 36px, same semantic size API |
| Touch | Shared buttons/tabs expand to at least 44px with coarse pointers |

Use `PaneHeader` for titles and actions: `variant="pane"` (default) for sidebars, `variant="page"` for main page titles, and `variant="section"` for compact section titles. The component owns the variant classes; feature CSS must not override header geometry or typography. Put primary page actions in its `actions`; do not insert standalone buttons between the header and tabs. Equivalent tabs share Tabs: keyboard arrows wrap, Home/End work, only the active tab is a keyboard stop. Supply panel IDs and `aria-labelledby` for panels.

Use `FormField` for labels, help, validation and actions. Use `ToggleField` for a labeled boolean setting with help text, and `Toggle` for a standalone switch; both use the shared control styles. Use `SearchInput placement="content"` for searches within the main content; sidebar searches use the default placement. Actions are siblings of the label so clicking an action does not activate the form control. Feature styles must account for `.form-field-heading` rather than depending on a label containing buttons.

Group settings by spacing. Keep descriptions 4–6px from their labels, with 16–24px between sections. Reserve rules for functional boundaries such as tables, input outlines and focus states.

## Typography

- Use the shared type scale. The default UI body is 14px. Long-form messages and notes use 15px with unitless leading. Keep labels at 11px or above.
- Limit natural-language blocks with `--prose-width`. Keep the surrounding reading canvas, code, tables, media and editable fields independent. Use balanced headings and pretty wrapping for settled prose.
- Keep fixed quantities together with `\u00a0` in translations. Preserve user text, commands, file paths and copyable values. Check narrow columns in both languages, especially around the 920px navigation breakpoint.

## Appearance and responsive layouts

The root palette is dark. The light overrides live under `:root[data-theme="light"]`. The pre-render script in `index.html` restores the same `weiagent-theme` preference as the sidebar. Use paired surface and text tokens. Check hover, selected, disabled, focus and error states in both palettes. Keep a minimum 4.5:1 contrast for normal text. Markdown blocks use `--surface-code`, `--text-code` and the `--syntax-*` palette. Check highlighted code and command output when switching themes without reloading.

Use container queries for forms and tables sharing space with the navigation panes. At narrow widths preserve row actions, field labels and sorting. Check populated tables as well as empty results. Verify long translated labels, model options, errors and the last row with the mobile navigation visible.

## Runtime ownership

Use `usePolling` / `pollWhileVisible` for serial presentation refreshes. Each effect disposes its loop and guards late response writes. Use `useNow` for elapsed labels instead of creating per-row intervals. The mounted chat keeps stream/draft state; `ViewActivityContext` suspends presentation work while another page is active.

Use `useObjectUrl` for protected image URLs; its owner aborts fetches and revokes URLs. Keep large attachment drafts in IndexedDB. Cache eviction must not drop unsaved user data.

## Checks

Run `npm run verify` from `frontend` for linting, translation checks, tests, production build and initial bundle budgets. Then run `npm run test:browser` with Chrome installed. It opens each route in a fresh document with mock APIs at 1440, 1024, 921, 768, 390 and 320 CSS pixels. It also checks the first model setup, chat drafts, touch input, keyboard navigation, task creation, skill import dialog and schedule editor. The mobile settings journey covers theme persistence, invalid port input, proxy editing, log payloads, image model options and returning from provider setup.

- Keep the next action available in the visible pane. On mobile the list and detail views are separate screens.
- Check short and long labels in both languages. Narrow tabs can use `shortLabel` while keeping a descriptive accessible name. Avoid directions such as “on the left” that break when a form stacks.
- Give empty results a way to clear the filter. Keep untouched form fields neutral and show validation after blur or attempted submission.
- Verify loading, failure, retry and empty states. Try keyboard-only navigation and touch input. Include a browser journey for changes to multi-step flows, including the return path and unsaved input.
