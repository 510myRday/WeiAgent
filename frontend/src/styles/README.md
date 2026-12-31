# Frontend UI conventions

## Cascade and ownership

`layers.css` sets the order once. Later layers win for normal declarations.
Keep each rule with its component, including its media and container queries.

| Layer | Owner | Responsibility |
| --- | --- | --- |
| tokens | `foundation/{geometry,type,palette,effects}.css` | Spacing, control sizes, type, themes, elevation and motion |
| base | `base.css` | Reset, fonts and native elements |
| layout | `layout.css` | Workspace columns, scroll ownership and page bounds |
| components | `components/` | Reusable controls, cards, headers, lists, navigation, dialogs and feedback |
| patterns | `patterns/` | Layouts shared by related screens, including tool options and schedule fields |
| features | `features/` | Content specific to a screen or workflow |
| visibility | `visibility.css` | List/detail switching and collapsed panes |
| accessibility | `accessibility.css` | Hidden state, keyboard focus, reduced motion and forced colors |

Import a root entry from TypeScript. Each entry contains imports only. Add a new rule to its existing owner or register a module in one entry, for example `@import './features/chat/composer.css' layer(features);`. An unlayered application rule would outrank all of these layers. Keep third-party fonts and KaTeX separate.

- `index.css` loads the shared UI, chat and groups. Keep other routes lazy.
- `configuration.css` covers agents, settings, skills and tools. `channels.css`, `monitor.css`, `tasks.css` and `scheduling.css` belong to their panels.
- `schedule-time.css` travels with ScheduleTimeFields for both schedule editors. `markdown.css` loads syntax highlighting with the Markdown renderer.
- Change shared geometry through a component prop or token. A feature can position a control and decide when its surrounding layout wraps. For runtime dimensions such as a virtual row offset or a tree depth, pass only the varying value from React.

`npm run lint:styles` checks the entry graph, layer assignment, duplicate top-level selectors in the same layer and missing custom properties without fallbacks. Stylelint also guards control ownership, raw sizes, focus outlines, selector specificity and `!important`.

## Geometry and reuse

| Element | Contract |
| --- | --- |
| Content | `--content-max-width`, centered with stable scrollbar space |
| Page gutter | `--page-inline-padding`; 14px on mobile |
| Page/header gap | `--section-gap` 24px (20px mobile). Flex pages declare `--page-flow-gap` to avoid double spacing |
| Sidebar inset | `--pane-inset` 12px for search, new chat and lists |
| Label / action / row / form gaps | `--label-gap` 4px, `--action-gap` 8px, `--row-gap` 12px, `--form-gap` 16px |
| Card inset | `--card-padding` 20px (16px mobile) |
| Input | `--control-height` (40px) |
| Button | `--button-height` (36px), `size="sm"` (28px), `size="lg"` (44px) |
| Icon button | 36px, same semantic size API |
| Touch | Shared buttons/tabs expand to at least 44px with coarse pointers |

Use `PaneHeader` for titles and actions: `variant="pane"` (default) for sidebars, `variant="page"` for main page titles, and `variant="section"` for compact section titles. The component owns the variant classes; feature CSS must not override header geometry or typography. Put primary page actions in its `actions`; do not insert standalone buttons between the header and tabs. Equivalent tabs share Tabs: keyboard arrows wrap, Home/End work, only the active tab is a keyboard stop. Supply panel IDs and `aria-labelledby` for panels.

Use `FormField` for labels, help, validation and actions. Use `ToggleField` for a labeled boolean setting with help text, and `Toggle` for a standalone switch; both use the shared control styles. Use `SearchInput placement="content"` for searches within the main content; sidebar searches use the default placement. Actions are siblings of the label so clicking an action does not activate the form control. Feature styles must account for `.form-field-heading` rather than depending on a label containing buttons.

Use `StatusBadge` with a translated label. Pass the domain status or an explicit tone. Unknown states use neutral colors. Use `ToolOptions` for the shared header, back action and save state of agent overrides. The default settings page already owns its header.

Use `surface-card` for a frame and `surface-inset` for padding. The `form-card` and `settings-card` presets include both. Group settings by spacing. Keep descriptions 4–6px from their labels, with 16–24px between sections. Reserve rules for functional boundaries such as tables, input outlines and focus states.

## Typography

- Page titles use 24px, pane titles 18px and subheadings 16px. At 560px and below page and pane titles use 21px and 17px.
- Use 15px for reading, 14px for body text, 13px for form labels and descriptions, 12px for secondary text and 11px for compact metadata. Choose a unitless line-height token from `foundation/type.css`.
- Let UI descriptions and hints wrap across the available column, leaving room for adjacent actions. All `PaneHeader` variants follow this rule. Reserve `--prose-width` for reading text and centered empty states. Use balanced headings and pretty wrapping for descriptions.
- Keep fixed quantities together with `\u00a0` in translations. Preserve user text, commands, file paths and copyable values. Check narrow columns in both languages, especially around the 920px navigation breakpoint.

## Appearance and responsive layouts

The root palette is dark. The light overrides live under `:root[data-theme="light"]`. The pre-render script in `index.html` restores the same `weiagent-theme` preference as the sidebar. Use paired surface and text tokens. Check hover, selected, disabled, focus and error states in both palettes. Keep a minimum 4.5:1 contrast for normal text. Markdown blocks use `--surface-code`, `--text-code` and the `--syntax-*` palette. Check highlighted code and command output when switching themes without reloading.

Use container queries for forms and tables sharing space with the navigation panes. At narrow widths preserve row actions, field labels and sorting. Check populated tables as well as empty results. Verify long translated labels, model options, errors and the last row with the mobile navigation visible.

## Runtime ownership

Use `usePolling` / `pollWhileVisible` for serial presentation refreshes. Each effect disposes its loop and guards late response writes. Use `useNow` for elapsed labels instead of creating per-row intervals. The mounted chat keeps stream/draft state; `ViewActivityContext` suspends presentation work while another page is active.

Use `useObjectUrl` for protected image URLs; its owner aborts fetches and revokes URLs. Keep large attachment drafts in IndexedDB. Cache eviction must not drop unsaved user data.

## Checks

Run `npm run verify` from `frontend` for linting, translation checks, tests, production build and initial bundle budgets. Then run `npm run test:browser` with Chrome installed. It checks title sizing, overflow, mobile pane visibility and shared button height. It opens each route in a fresh document with mock APIs at 1440, 1024, 921, 768, 390 and 320 CSS pixels. It also checks the first model setup, chat drafts, touch input, keyboard navigation, task creation, skill import dialog and schedule editor. The mobile settings journey covers theme persistence, invalid port input, proxy editing, log payloads, image model options and returning from provider setup.

- Keep the next action available in the visible pane. On mobile the list and detail views are separate screens.
- Check short and long labels in both languages. Narrow tabs can use `shortLabel` while keeping a descriptive accessible name. Avoid directions such as “on the left” that break when a form stacks.
- Give empty results a way to clear the filter. Keep untouched form fields neutral and show validation after blur or attempted submission.
- Verify loading, failure, retry and empty states. Try keyboard-only navigation and touch input. Include a browser journey for changes to multi-step flows, including the return path and unsaved input.
