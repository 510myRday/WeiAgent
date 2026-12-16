# Frontend UI conventions

## Ownership

- `tokens.css`: colors, typography, spacing, radii and control sizes, including the shared coarse-pointer minimum target.
- `layout.css`: workspace columns, content width and scroll ownership.
- `components/controls.css`: Button / IconButton geometry and variants.
- `components/panels.css`: PaneHeader, FormField, section cards, empty/save/error states.
- `components/tabs.css`: shared Tabs and existing workspace tab styling.
- `components/navigation.css`: rail, mobile navigation and contextual return.
- `features/*.css`: feature content layout only. Stylelint rejects unscoped shared component selectors here.
- `responsive.css`: application breakpoints and feature adaptations. Shared components own their own responsive geometry.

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

A settings card may be a boxed feature section or a nested divider section; both consume the shared inset tokens. Feature-specific grids and field order remain local.

## Runtime ownership

Use `usePolling` / `pollWhileVisible` for serial presentation refreshes. Each effect disposes its loop and guards late response writes. Use `useNow` for elapsed labels instead of creating per-row intervals. The mounted chat keeps stream/draft state; `ViewActivityContext` suspends presentation work while another page is active.

Use `useObjectUrl` for protected image URLs; its owner aborts fetches and revokes URLs. Keep large attachment drafts in IndexedDB. Cache eviction must not drop unsaved user data.

## Checks

Run `npm run lint`, `npm run lint:styles`, `npm run check:i18n`, `npm test`, and `npm run build` from `frontend`. These do not replace browser layout verification. Review at 1440px, 1024px, 768px and 390px, including long Chinese/English labels, empty/error/loading states and keyboard use.
