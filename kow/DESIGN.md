# KOW design plan (draft)

Status: proposal, nothing agreed. Visual and interaction design only. It does not
pick a stack (F3). `DISCUSSION.md` stays the record of scope topics.

## Goal

KOW should look like a tool made by someone who uses it, not like generated
boilerplate. It is an operations tool for one kind of person, the server admin,
so it should be dense, scannable and honest about state.

## What "slop" means here

Signs to avoid:
- Default component-library look with no choices made (stock shadows, radii,
  blue buttons).
- Purple or blue gradients, decorative blobs. Glass only for the navigation
  layer, never on content and never on glass (see "Material" below); bare
  glassmorphism, or glass used to decorate a content panel, is slop.
- Card inside card inside card, with the same padding everywhere.
- A centred hero and a marketing tone ("Unlock the power of your library").
- Emoji as icons, or a mix of icon sets.
- Charts that show nothing (sparklines with no axis, donut charts for two
  numbers).
- Invented numbers and lorem text in mock-ups.
- Cheerful empty states that say nothing useful.
- Every screen shaped the same, regardless of the task.

## Material: glass chrome, quiet surfaces for content

Apple's Liquid Glass guidance is the reference (WWDC25 session 219,
<https://developer.apple.com/videos/play/wwdc2025/219/>). Liquid Glass is "best
reserved for the navigation layer that floats above the content"; content such
as a table view stays out of it, because it "would compete with other elements
and muddy the hierarchy"; and "always avoid glass on glass". Its signature is
lensing and a crisp specular highlight that follows the geometry, not soft
interior shading. Tint is for primary actions only. Reduced Transparency makes
the material frostier and Increase Contrast adds a border.

KOW splits the materials by layer. The header, side rail, menus, drawers and toasts
keep the glass recipe: that is the navigation layer. Content is not glass:
dashboard panels and stat tiles, the Libraries tables and their rows use a quiet
`Surface` — a low white fill over a dark base, a hairline border, and a crisp
1px lit top edge that fades toward the corners. No blur, no vignette, no dim
gradient over the fill. Pending placeholders stay dashed, transparent and
unlit. Nothing stacks glass on glass, or surface on surface. Contrast is
measured on the brightest backdrop in `TOKENS.md`; the base under the fill is
what keeps muted text at 8.3:1.

## Principles

1. **Truthful.** Every number and status comes from the API. If moss does not
   provide it, the screen does not show it (see `API.md` gaps).
2. **Dense and scannable.** Tables and lists with aligned columns before cards.
   Show the thing the admin came to check first.
3. **State is designed, not an afterthought.** Every screen has defined
   loading, empty, error, stale and "server unreachable" states. Stale data
   shows its age.
4. **Function before decoration.** Colour means status. Motion means change.
   Nothing is there only to look busy.
5. **Plain copy.** Short, specific, imperative. Say what happened and what to
   do. No marketing words, no exclamation marks.
6. **Different tasks look different.** A dashboard, a settings form, a file
   inspector and a log view have different shapes. Do not force one layout.
7. **Keyboard and screen reader basics from day one.** Visible focus, logical
   order, contrast that meets WCAG AA.

## Process

1. **References.** Pick three to five tools whose feel we want, and two or
   three we do not. For each, write one line on what to take. Candidates to
   discuss: Sonarr and Radarr (the audience's habit), Grafana, Proxmox, the
   Tailscale admin console, Linear. The user chooses.
2. **Foundations before screens**, kept in a plain tokens file so they are not
   tied to a stack: type scale, spacing grid, colour roles (neutrals, one
   accent, success, warning, danger, info), one icon set, border and radius
   rules, density levels. Dark mode is designed from the start.
3. **Wireframes with real data.** Use the moss mock (Prism on the OpenAPI spec)
   to fill screens with real shapes, plus worst cases: very long titles, 10,000
   items, zero items, an error halfway through, a stale response.
4. **Hardest page first** (the dashboard), then two contrasting pages (a
   settings form, a table with filters) to test that the foundations hold.
5. **Review gate.** At each slice the user looks at screenshots against the
   slop list above and the references. Anything that fails gets fixed or
   written down as a deliberate exception.
6. **Component inventory.** Only after pages work: list the repeated pieces
   (status badge, table, key-value block, empty state) and keep them few.

## Checklist for every screen

- [ ] Each value traces to an API field.
- [ ] Loading, empty, error, stale and offline states exist.
- [ ] The first thing on screen answers why the admin came.
- [ ] Only one icon set, only the colour roles from the tokens file.
- [ ] Copy has no marketing words and says what to do on errors.
- [ ] Works with keyboard only; focus is visible; contrast meets AA.
- [ ] Looks right with the worst-case data.

## Resources (from a research subagent; links not yet opened by me)

Reported as read by the subagent unless marked otherwise. Check before relying.

- Google `DESIGN.md` format (alpha, Apache 2.0):
  https://github.com/google-labs-code/design.md . YAML tokens plus prose
  (Overview, Colors, Typography, Layout, Elevation, Shapes, Components, Do's and
  Don'ts). The `@google/design.md` npm package lints (contrast, broken
  references), diffs and exports tokens. Stack-agnostic. Best fit for KOW.
- Anthropic frontend-design skill (process and anti-cliché list; examples lean
  to landing pages, so say this is a dense work surface):
  https://github.com/anthropics/claude-code/blob/main/plugins/frontend-design/skills/frontend-design/SKILL.md
- Anthropic cookbook, prompting for frontend aesthetics:
  https://platform.claude.com/cookbook/coding-prompting-for-frontend-aesthetics
- "How to Fix AI Slop in Web Design, Tell by Tell":
  https://capitalandcompute.net/blog/fix-ai-slop-design/ . Key point: banning
  one set of defaults produces a second set. Delete invented metrics; use
  tables for tabular content.
- shadcn/ui theming (semantic token naming worth borrowing; ties to React and
  Tailwind, so not adopted):
  https://ui.shadcn.com/docs/theming
- Refactoring UI (paid, $99 to $149): https://www.refactoringui.com
- Google Stitch (screen mock-ups, can reportedly generate `DESIGN.md`; features
  and price unverified): https://stitch.withgoogle.com
- getdesign.md (https://getdesign.md/) fed by the repo
  https://github.com/VoltAgent/awesome-design-md . Ready-made `DESIGN.md` files
  that imitate known products (reported: Apple, Notion, Linear, Stripe, Vercel;
  Grafana not in the repo list, maybe in the site's larger catalog, unverified).
  MIT licence, free; the site also mentions paid products, prices not seen.
  Each file has nine sections (theme, colours, typography, components, layout,
  elevation, do's and don'ts, responsive, agent prompt guide) plus HTML previews.
  Unofficial: extracted from public sites, "as is". Use as reference, "inspired
  by", never copy logos or names. CLI reportedly `npx getdesign list` and `add`
  (untested). Suits a dense admin tool; Linear, Vercel and Stripe are the
  likeliest fits.
- designmd.ai: community library, anonymous owner, unclear licences. Low trust.
- Media server UI references, with the caveat that most came from memory, not
  opened pages: Tautulli screenshots (https://tautulli.com), Seerr docs
  (https://docs.seerr.dev), Sonarr forum complaints about low-contrast text
  (https://forums.sonarr.tv/t/gui-legibility-issues-with-v3/19775).

## Suggested workflow (leaning)

1. One-paragraph brief: who uses KOW, their main jobs, density goal.
2. The user collects three to five screenshots of admin tools they like and
   says what they like in each.
3. Token plan: four to six named colours, one or two type families, spacing and
   radius scale. Reject second-wave defaults (neon on near-black, uniform cards).
4. Write the result as a Google-format `DESIGN.md`, with an explicit Do's and
   Don'ts section for admin screens (tables over cards, compact rows, status
   colour with a meaning, no invented stats, no decorative motion).
5. Lint contrast with the package. Export tokens once the stack is chosen.
6. Point `AGENTS.md` at the design file. Require a screenshot and critique per
   new screen ("remove one accessory").
7. Review the first two or three screens by hand and add the corrections to the
   Don'ts list.
- File naming: this plan is `DESIGN.md` for now. When the token document exists
  it takes the name `DESIGN.md` (the format expects it) and this plan moves to
  `DESIGN-PLAN.md`. Not decided.

## Patterns from media server admin UIs (subagent, mostly from memory)

Take: a left nav grouped by task (Library, Requests, Config, System); one shared
table with column picker, filters and saved views; a detail page or drawer for
one item (media inspector); a dashboard with live activity and a running-tasks
log; status chips with a reason and a retry; a basic/advanced split; policy
rules as a readable ordered list.

Avoid: one very long settings page; heavy modals and nested menus; low-contrast
grey text; hidden state; settings spread over tabs with no search; mixed old and
new patterns after a partial rewrite.

## Answers so far (leaning, not agreed)

- Density: between Grafana and Sonarr. Compact table rows, plain labels, few
  panels per screen.
- Theme: both light and dark from the start, dark first.
- Tone: some personality. Not yet defined (name treatment, accent colour, a
  mascot or none).
- Reference: Linear, through a pasted StyleKit "Linear Style" kit (near-black
  `#0a0a0b`, Inter, 1px `white/10` borders, `rounded-lg` max, no shadows, one
  indigo accent `#5e6ad2`, fast 150 ms opacity hovers). Other references (Sonarr,
  Grafana, Proxmox, Tailscale) were not picked.

- Glass, decided, and then narrowed: the Apple-style glass from
  `design/preview/index.html` is kept for the navigation layer only (header,
  side rail, menus, drawers, toasts). Content moved off it after the shared recipe
  read as "too round": the radial vignette, dim layer, uniform blur and inset
  highlight made panels feel pillowy, and the guidance says content should stay
  out of the material. Panels, tiles and table rows are now quiet `Surface`s
  with a hairline and a crisp lit top edge; the vignette recipe is superseded.
  The slop-list ban on "glassy cards" stays, now as "glass only for chrome"
  (see "Glass for chrome, Surface for content" in `TOKENS.md`).

### Where the Linear kit and this plan disagree

Decide each before writing the tokens file.

- **Light mode.** The kit forbids light backgrounds. The answers above want both
  themes. Take Linear's dark theme as is and design a light theme from the same
  roles, which the kit does not cover.
- **Monospace.** The kit bans `font-mono`. KOW shows paths, ids, codecs and log
  lines, where alignment matters. Suggest a mono face for data only.
- **Gradient button.** The kit's primary button is an indigo-to-violet
  gradient, which the slop list above rules out. Suggest a flat accent fill.
- **Marketing templates.** The kit's hero, footer and card grid are landing
  page shapes. KOW needs none of them (principle 6). Take the tokens, not the
  templates.
- **Self-contradiction.** The kit's own self-check lists Inter as overused and
  also requires it. Inter is a defensible choice for a dense tool, but it is a
  choice, not a default.
- **Personality.** Linear is restrained. "Some personality" has to come from
  somewhere other than decoration: the accent, the wording, a name treatment.
- **Tailwind classes.** The kit is written as Tailwind class names, which ties
  it to a stack (F3). Keep the values (colours, sizes, radii) in the tokens file
  and drop the class names.

## Open questions for the user

- What does "some personality" mean for KOW: a name treatment, a mascot, a
  different accent, or wording?
- Keep Linear's indigo `#5e6ad2` as the accent, or pick your own?
- Do you have a hand-drawn or tool-made sketch of any page already?
- Which two or three tools do you not want KOW to feel like?
