# Ultrawide (21:9 and wider)

When the window is at least 821px wide and at least 21:9, Home's hero and a title's hero are no cards. They are the
page's backdrop, edge to edge of the window. On the left is a soft blurred copy of the art, behind the text. On the
right is the sharp art, which fades in from its left edge. The art fades into the page below the hero, under the
season chips or the movie's Details. The soft copy is a small picture that the hero blurs in a canvas
(`soften` in `packages/shared/src/components/Hero.tsx`), stretched across the layer. It is not a CSS `filter: blur()`,
because Safari blurs a layer that wide tile by tile. The ultrawide rules are the `(min-width: 821px) and (min-aspect-ratio: 21 / 9)` blocks in
`apps/app/src/home/HomePage.css` and `apps/app/src/title/TitleDetail.css` (the `min-width: 761px` blocks are the wide
hero below that). On the title page the hero's text and list are zoomed by `--hero-scale` (home-layout.md), and the
title is a button that opens the details dialog.

## Sub-features

- `uw-home` Home's hero is as wide as the window. Its soft layer is the pre-blurred picture (`background-image`
  `url("data:…")`), stretched over the layer with no hard column.
- `uw-open` a poster on Home opens its title page (`#/title/<id>`), with button `Play`.
- `uw-layout` the title's hero is as wide as the window with no rounded corners. Its soft layer is the
  pre-blurred picture, with `filter: none`. The body is at most 2200px wide and centred (`--page-w`): the hero's text,
  Details and the first poster of `More from` share its left edge.
- `uw-seams` the soft backdrop has no hard column. A blur that Safari draws tile by tile has a step every 512px.
- `uw-glass` after the pointer goes over the hero's glass buttons (`Back`, `More actions`, `Mark watched`) and
  leaves, no dark square stays behind a button.
- `uw-menu` menu `More actions` opens over the backdrop and closes with Escape.
- `uw-scroll` the wheel scrolls the page, and the art is still drawn after the scroll.
- `uw-more` a poster in region `More from the library` opens that title, and the hero's `Back` returns.

## How to get to it (user POV)

- A window at 21:9 or wider: a 2560x1080 or 3440x1440 monitor, full screen. A 16:9 window shows the hero card
  instead.
- Home (`#/`), then any poster opens its title page (`#/title/<id>`).

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`.
- The copied data has the movie `Avengers: Endgame` (library `Cinema 4K`) on a Home shelf, with a backdrop and a
  logo, and at least one other title in its library (the `More from Cinema 4K` row).
- The art is on the same origin as the app, so the canvas can read it. Art from another origin without CORS
  keeps the CSS blur.

**Scripted.** `node --no-warnings $V drive ultrawide` (Chrome), and `drive ultrawide --webkit` (Playwright's WebKit).
The journey opens its own pages at 2560x1080 and 3440x1440. At each size it does every step above. The pixel
checks are in `bin/pixels.mjs`. Each step logs its numbers in `steps.log`.

- `uw-home` and `uw-seams`: the area left of the sharp art and above the text. The worst column-to-column step must be
  below `max(1.5, 6 x the typical step)`.
- `uw-glass`: the luminance of each button's corner must be within 25 of the page just outside the box.
- `uw-scroll`: the mean luminance of the art's middle, under the header, must be above 25.

**Safari pass (required for a change to the hero's layers).** Chrome and Playwright's WebKit do not draw these
bugs: with the old CSS blur both pass `uw-seams`. Use the Safari MCP tools on the same run:

1. `create_tab` at `<appUrl>/app/#/login`, `set_viewport_size` 2560x1000, and sign in as the viewer with the form
   (`page_interactions` `type` into `Username` and `Password`, `pressReturn`). The password is `viewer.password` in
   `kow/e2e/.state/verify-kownip/state.json`.
2. Open the title. `screenshot` with a `savePath` in the evidence folder. With `evaluate_javascript`, read the
   rects of `.td .hero`, `.td .hero-fill > .hero-picture` and `.td .hero-copy h1`. Safari's screenshot is 1:1 with
   CSS pixels when `innerWidth` is the image width. Check that first, and scale the rects if it is not.
3. Score it: `node --no-warnings $V measure <png> '[["blur","edges",{"x":0,"y":<hero.y+60>,"width":<picture.x-40>,"height":<h1.y-hero.y-80>}]]'`.
4. Hover `Back`, `More actions` and `Mark watched`, move to the genres line, `screenshot`, and score each
   button's rect with `corners`.
5. Scroll 300px over the hero (`page_interactions` `scroll`), `screenshot`, and score the art under the header
   with `mean`.
6. `close_tab`.

Reference scores from real Safari on 2026-12-14, the same title at 2560 wide:

| Check | Broken | Fixed |
|---|---|---|
| `edges` worst / typical | 5.3 / 0.32 at x=512 (CSS blur, tile seams) | 0.63 / 0.32 |
| `mean` of the art after the scroll | 0.1 (`will-change: transform` on the soft layer) | 103.1 |
| `corners` | 48.1 (the user's screenshot, `More actions`) | 0.7 (`Mark watched` in the same shot) |

## Gotchas

- `HomePage.css` still sets `filter: blur(80px)` on `.hero-wide-blur` in two places: in the 821px block, overridden
  for Home's own hero by the later rule that sets `filter: none`, and on `.hero-outgoing` (the hero that fades out).
  `uw-home` checks `filter: none` on the hero that shows.

- 2026-12-14: Safari blurred the wide soft layer (`filter: blur(80px)` across about 2700px, under the fill's
  mask) tile by tile. This made seams every 512px and black squares behind the glass buttons. The fix
  `will-change: transform` removed the seams, but Safari then stopped drawing the backdrop after any scroll. The
  layer now carries a canvas-blurred picture and no filter. A change that brings back a CSS blur on that layer
  must pass the Safari pass, not only the journey.
- 2026-12-14: the soft picture at first tiled at its own 256x144 size on Home. React updated the layer's
  `background` shorthand in place when the picture arrived, which reset `background-size` and `background-repeat`.
  The title page hid it with its `!important` size. `WideBlur` now makes a new element (a new `key`) instead.
  `uw-home` scored that screenshot 24.9 against a typical 0.88.
- Playwright's WebKit renders the CSS blur smoothly. The `--webkit` drive guards the user path and the soft-layer
  DOM checks, not the Safari compositing bugs.
- A safaridriver WebDriver session does not start while the Safari MCP tools hold Safari, so the Safari pass
  uses those tools.
- `set_viewport_size` 2560x1000 in the Safari MCP gave `innerWidth` 2226 and a PNG 2560 wide: scale each rect by
  PNG width / `innerWidth` before `measure`. Safari pass on 2026-12-14 (fixed code): `edges` 0.65 / 0.33, `corners`
  at most 0.9, `mean` 112.5; files in `<evidence>/safari-pass/`.
- At 3440x1440 a movie page fits the window, so there is nothing to scroll. The journey logs that and still
  checks the art.
- Two buttons are named `Back` on a title (the top bar's and the hero's). Scope to `.td .hero`.
- The Home blur area starts below the header bar (the `banner`). The bar floats over the hero, and its logo made a hard
  column at x=137 in the measure (2026-12-17, after #77 made the bar grow with the window).
- Home draws its lower shelves as they scroll into view, so `uw-open` scrolls with the wheel until the card is there,
  and clicks a corner of the poster (its centre is the Play disc, which takes the click) (2026-12-17).
