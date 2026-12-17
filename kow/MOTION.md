# KOW motion

Every animation in KOW should feel smooth and slightly springy, never linear and never
the browser default. Curves come from [easingwizard.com](https://easingwizard.com) (Bézier,
Spring, Overshoot families), stored as tokens in `packages/shared/src/tokens/kow.css`.

## The rule

1. **Never write `ease`, `ease-in`, `ease-out`, `ease-in-out` or `linear`** as a timing function,
   and never write a raw `cubic-bezier(...)` or `linear(...)` in a component. Use an `--ease-*`
   token.
2. **Never write a raw duration** in a transition or animation. Use a `--dur-*` token.
3. **Under reduced motion nothing slides or zooms; things only fade.** `base.css` does this for every
   element. A new animation is still by default: let it fade instead when it shows something that
   arrives or leaves (see Reduced motion). Never write the `prefers-reduced-motion` media query.
4. **Animate `transform`, `translate`, `scale`, `opacity` and colours.** Not `width`, `height`,
   `top`, `left`, except where a component already does (grid columns in `AppShell`, pill width in
   `Tabs` and the Watch Together header pill; the Home search panel eases its width, result height and poster size through registered custom properties).
5. Motion marks change: something arriving, leaving, moving or being toggled. Nothing animates at
   rest, except the swipe preview in Preferences (`SwipeDemo`): it repeats in view, and has a pause button. Hover must not restyle, only expand (see `Magnifier`).

## Tokens

| Token | Curve | Use for |
|---|---|---|
| `--ease-out` | `0.22, 1, 0.36, 1` | **Default.** Things arriving: drawers, pages, menus, fades in |
| `--ease-in-out` | `0.32, 0.72, 0, 1` | Things travelling between two places: sliding pills, header hide/show, layout shifts |
| `--ease-soft` | `0.33, 1, 0.68, 1` | Quiet changes: tooltips, hover colour, exits |
| `--ease-overshoot` | `0.34, 1.56, 0.64, 1` | A small pop: toggles snapping on, a lock closing, badges appearing |
| `--ease-elastic` | `0.32, 1.4, 0.5, 1` | Lively scale: magnifier lens, icon growth, press release |
| `--ease-spring` | `linear()` spring | Rare hero moments that should visibly wobble. Max one per screen |

| Token | Value | Use for |
|---|---|---|
| `--dur-fast` | 150ms | Colour, opacity, hover |
| `--dur-stagger` | 30ms | The step between items that arrive one after another (a `transition-delay`, not a duration): the title actions row |
| `--dur-base` | 220ms | Small movement, tooltips, toggles |
| `--dur-slow` | 380ms | Pills and layout shifts that travel a distance |
| `--dur-morph` | 700ms | A picture travelling between two layouts (a card growing into the title hero, and back), with `--ease-in-out` |
| `--dur-loop` | 1100ms | One turn of a loading indicator that repeats while something is awaited, with `--ease-in-out` so it surges and settles instead of spinning at one speed |
| `--dur-loop-slow` | 1800ms | One pass of a slow sweep across a progress bar (the highlight on a running job), with `--ease-in-out` |
| `--dur-instant` | 70ms | A hover box clearing before something else moves (the side rail, after a click on the tab under the pointer) |
| `--stagger-step` | 120ms | The step between rows of a loading list that pulse one after another (a delay, written `calc(var(--stagger-step) * n)`) |
| `--dur-wash` | 900ms | A colour change across the whole screen (the backdrop moving to a new scheme), with `--ease-soft` |

| `--dur-reduced` | 150ms | Every movement duration under reduced motion. Only `base.css` uses it |

`--ease-spring` is a hand-approximated spring (replace it with an easingwizard.com export if it looks off) written as a `linear()` easing, so it needs a longer duration than the Béziers
(`--dur-slow` or more) to show its settles. Browsers without `linear()` drop the declaration;
put a Bézier fallback on the line before it.

## Choosing

- Entering → `--ease-out`. Leaving → `--ease-soft`, shorter than the entrance.
- Moving a thing from A to B → `--ease-in-out`.
- Toggling or confirming something small → `--ease-overshoot`.
- Scaling in response to the pointer → `--ease-elastic`.
- Colour and opacity only → `--ease-soft` at `--dur-fast`. No overshoot on colour: it can't
  overshoot visibly and looks like a flicker.
- Keep overshoot to roughly 10% past the target (scale 1 → 1.1 at most for UI). More reads as a toy.
- Pointer-tracking motion (scrub, drag) has no transition while the pointer is down; the
  transition returns on release.

## Reduced motion

The person sets it in Preferences > Appearance > Effects: Follow system, On or Off (kept in this
browser). On and Off override the device. `applyLook` turns the answer into one attribute,
`data-reduced-motion` on `<html>`, for CSS and scripts. Only `motion/reducedMotion.ts` asks the device;
a test checks this.

While it is on, `base.css`:

- keeps transitions of opacity, visibility, colours, shadows and filters only. Position and size
  change at once;
- gives the movement durations one value, `--dur-reduced`, and makes the staggers 0;
- stops every animation, unless its component names a replacement.

To let an animation fade instead, put `--reduced-animation` beside it. It does not inherit, so the
children stay still.

```css
.panel { animation: panel-in var(--dur-base) var(--ease-out); --reduced-animation: var(--reduced-fade); }
.panel[data-static] { animation: none; --reduced-animation: none; }
```

| Token | Use for |
|---|---|
| `--reduced-fade` | Something that arrives: fade in |
| `--reduced-fade-out` | Something that leaves with an animation: fade out, and stay out |
| `--reduced-pulse` | A spinner: a slow pulse of opacity, so it still says "busy" |

A hidden state that pairs `opacity: 0` with a `transform` or `scale` jumps before it fades. Reset that
part in `html[data-reduced-motion] .thing`.

In a script, call `reducedMotion()` when the movement starts, not when the module loads. For a scroll,
use `scrollBehavior()`. A view transition does not run.

## Adding a new curve

Design it at easingwizard.com, then add it to `packages/shared/src/tokens/kow.css` as `--ease-<name>` with a comment
saying what it is for, and add a row to the table above. Do not paste a one-off curve into a
component. If the existing tokens fit, use them.

## Checklist before calling an animation done

- [ ] Timing function is an `--ease-*` token, duration a `--dur-*` token.
- [ ] Looks right at 390px and desktop width, watched in a browser, not just read in CSS.
- [ ] With Reduce motion on (Preferences > Appearance > Effects) it fades or is still, and reaches its final state.
- [ ] Interrupting it (hover out mid-way, toggling twice quickly) doesn't jump.

## Existing code to migrate

Older rules use raw values (`150ms ease`, `cubic-bezier(0.32, 0.72, 0, 1)` and so on). When you
touch one, swap it for the matching token; don't do a drive-by rewrite of files you aren't
otherwise changing.
