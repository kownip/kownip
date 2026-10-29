# Materials

Every translucent surface in KOW is one material role. A component names a role; it carries no look
of its own (no fill, blur, border or shadow). The roles, their properties and the token helper live
in `web/src/materials/materials.ts`; a theme implements them once in `tokens/themes/<name>.css`.

Glass is for the floating chrome layer only. Content is a quiet surface. Never glass on glass.

## Roles

| Role | Layer | Used by |
|---|---|---|
| `bar` | glass | `Header` (`Header.css .topbar`) |
| `rail` | glass | `Sidebar` (`.rail`, its items, `.rail-pill`, `.rail-toggle`) |
| `menu` | glass | `Menu`; the confirmation dialog (`ConfirmDialog`) |
| `sheet` | glass | `Drawer` |
| `toast` | glass | `Toast`; the phone's floating toolbar group |
| `tip` | glass | Tooltips in `Toolbar` and `Sidebar` |
| `control` | glass | `Tabs` (capsule and pill); lit icon buttons in `Header`, `Toolbar` and `Menu`; the header search field and avatar; the rail pill |
| `panel` | content | `Surface` panel, `Panel`; the list pages' section panels |
| `tile` | content | `Surface` tile, `Tile`; `PosterGrid` posters |
| `pending` | content | `Surface` pending, `PendingTile`; the list pages' empty state |
| `well` | content | Nested rows: list-page stats, failed-file, job and `.nest` lists |

`well` is in the contract because it is a distinct darker content material used in several places,
not a variation of `panel`.

**ConfirmDialog.** The confirmation dialog maps to `menu`. When it migrates, it takes the menu's
heavy glass, `blur(56px) saturate(1.6)` and `--radius-chrome`, replacing today's lighter menu glass
with no blur and `--radius-card`. That visual change is accepted.

**Tips.** The rail tooltip's opaque `17,17,17` at 94% is the canonical `tip` fill. The toolbar tip
uses the menu fill over the menu base instead (and no blur); it will take the rail tooltip's
material when migrated.

## Properties

Every role defines all eight. Content roles set `blur` to `none`, so the contract is uniform.

| Property | Meaning |
|---|---|
| `fill` | the translucent colour laid over the backdrop |
| `base` | the dim layer under the fill, or `transparent` |
| `blur` | the `backdrop-filter`, or `none` |
| `line` | the hairline border colour |
| `edge` | the brighter 1px top edge |
| `shadow` | the outer shadow, or `none` (the edge is separate) |
| `radius` | the role's canonical corner radius |
| `fallback` | the opaque fill used without `backdrop-filter` or with reduced transparency |

## Token naming

`--mat-<role>-<property>`, for example `--mat-sheet-blur`. `materialToken(role, prop)` returns the
name, and the role and property lists are typed, so a typo fails at compile time:

```ts
materialToken('sheet', 'blur') // '--mat-sheet-blur'
```

## Adding a theme

1. Copy `tokens/themes/glass.css` to `tokens/themes/<name>.css`.
2. Change the selector to `:root[data-theme="<name>"]` and set the values. Keep every token.
3. Import it from `web/src/styles/index.css`, or ship it as the only theme if it replaces glass.
4. Run `npm test` in `web/`: it reads every file under `tokens/themes/` and fails on a missing token
   or a `--mat-*` name outside the contract.

A theme is token values only. It does not target components.
