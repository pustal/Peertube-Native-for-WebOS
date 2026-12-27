//! **The paged reading viewport's arithmetic**, shared by the alert family's scrolling sheets (the
//! Person page's biography, `screens::person_bio`; Native PeerTube's Comments,
//! `screens::comments_panel`). Pure, so a key handler may never need text measurement to use it
//! (`person_bio`'s `step_page` says why that matters).

/// **The paging arithmetic, pure**: how many pages `content_h` of prose makes in a `view_h`
/// viewport stepping `step` px, and the furthest the block may scroll.
///
/// A page is a scroll POSITION, not a screenful — the step (200px) is smaller than the viewport, so
/// consecutive pages overlap. `pages` is therefore "how many distinct resting places are there",
/// which is one more than the number of whole steps the travel contains, and the LAST page is
/// pinned to `max_scroll` rather than to `(pages-1) * step`: the final step is a short one, and a
/// rail that stopped short of its track's end while the prose had visibly run out would be lying.
///
/// Content that fits is one page with no travel, which is what makes the rail and both feather
/// edges disappear together for a short biography.
pub(crate) fn paging(content_h: f32, view_h: f32, step: f32) -> (f32, usize) {
    let max_scroll = (content_h - view_h).max(0.0);
    if max_scroll <= 0.0 || step <= 0.0 {
        return (0.0, 1);
    }
    (max_scroll, (max_scroll / step).ceil() as usize + 1)
}

/// The scroll offset page `page` rests at — `(page-1)` whole steps, clamped to the travel. Pure.
pub(crate) fn scroll_at(page: usize, max_scroll: f32, step: f32) -> f32 {
    ((page.max(1) - 1) as f32 * step).min(max_scroll).max(0.0)
}
