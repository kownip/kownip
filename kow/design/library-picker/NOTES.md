# Library page studies

Five layout studies use the viewing app's token skin and navigation, and `design/home/data.js` for sample libraries and invented title artwork. They are prototypes, not an implementation or an API claim. Select A–E at the bottom; pin controls change the sample Browse menu for the current session. The artwork is the Home mock's generated placeholder art, not library artwork provided by moss.

- **A · Artwork grid**: easy visual scanning with recognizable title art; takes more space and depends on artwork availability.
- **B · Wide rows**: readable names and explicit pin actions with a small artwork preview; scales to more libraries.
- **C · Compact list**: a denser list, with a separate explanation column; favors names over artwork.
- **D · Library spaces**: adapts the Home mock's poster-fan tiles, making each library feel like a destination; uses the most space.
- **E · Pinned first**: separates pinned and other libraries, making Browse's contents visible at a glance; pinning moves a library between groups.

## Research and design implications

- [Apple: Collections](https://developer.apple.com/design/human-interface-guidelines/collections) recommends familiar grids or rows for visual content, and lists for text-heavy content. For kow, artwork can help recognize a library, but its name and pin control must still work when artwork is missing. A and B test the two approaches.
- [Apple: Menus](https://developer.apple.com/design/human-interface-guidelines/menus) recommends short, clear labels and prominent frequently used items. Pinned libraries lead the Browse menu; “View all libraries” stays present even when nothing is pinned.
- [Plex: Library Actions](https://support.plex.tv/articles/200392106-library-actions/) describes pinning sources to navigation while retaining unpinned sources under More. This supports the distinction between pinning and access; it does not establish what moss stores.
- [W3C: Button Pattern](https://www.w3.org/WAI/ARIA/apg/patterns/button/) calls for a stable accessible name for an `aria-pressed` toggle. A pin control retains its accessible name while the state changes. A plain changing “Pin”/“Unpin” action is another valid approach.
- [W3C: Menu and Menubar Pattern](https://www.w3.org/WAI/ARIA/apg/patterns/menubar/) specifies focus and arrow-key behavior for an ARIA menu. The prototype supports focus on open, arrows, and Escape; a production implementation should reuse kow's existing accessible menu behavior.
- The taste skill's app-screen guidance favors the primary task one click away, a small-screen layout that preserves the action, and content appropriate to real data. Pinning is visible on each library, and the examples derive counts from the Home fixtures. Option E's movement is a tradeoff: pinning explicitly causes a re-group, but moving a focused item can make the page harder to track.

Recommendation to test first: **B** for its clear library names, visible actions and capacity for more libraries; **A** is the more visual alternative if real library artwork can be supplied reliably. These are design judgments, not usability-test results. Empty, loading, error, missing-art and many-library states still need design and validation before implementation. Pin persistence and its scope need to follow the actual moss contract or an agreed client preference; the mock stores nothing.
