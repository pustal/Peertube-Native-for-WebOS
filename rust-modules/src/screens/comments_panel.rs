//! **Comments** — Native PeerTube's sheet of a video's newest comments, behind the video page's
//! Comments column (`screens::detail::about`).
//!
//! It is the Person page's biography sheet (`screens::person_bio`) holding comments instead of a
//! biography: the same centred 1120×676 alert, the same head ladder (eyebrow, title, identity
//! line), the same **scrolling, paged viewport** between two hairlines with a feathered edge and a
//! rail, the same footer. Its paging arithmetic is the one that sheet uses
//! ([`crate::ui::paging`]), so the two cannot drift apart; `person_bio`'s module doc explains the
//! ground, the dim and why nothing here animates from a clock.
//!
//! What it shows is what the video's page read (`peertube::comments::for_item`): the newest
//! [`crate::peertube::comments::PAGE`] threads, each as its author, its date and how many replies
//! it has, then its text, then the replies read with it (the newest threads' own, up to
//! [`crate::peertube::comments::ANSWERS`] each), indented under it. Nothing can be written: it is
//! a reading sheet, entered by OK on the column and left by BACK, and UP/DOWN page it.
use crate::peertube::comments::{Comment, Comments};
use crate::ui::paging::{paging, scroll_at};
use crate::ui::consts::{SCR_H, SCR_W, SDLK_DOWN, SDLK_UP};
use crate::ui::label::{Label, VAlign};
use crate::ui::text_view::TextView;
use crate::ui::theme;
use crate::ui::widgets;
use crate::ui::{Painter, Rect, Spring};
use std::ffi::CString;
use std::os::raw::c_uint;

// ---- geometry: the biography sheet's, so the two panels are one family --------------------------

const PANEL_W: f32 = 1120.0;
const PANEL_H: f32 = 676.0;
const PAD: f32 = theme::alert::PAD;
/// Air between two comments: a block gap, wider than a paragraph's, because each is its own voice.
const COMMENT_GAP: f32 = theme::space::LG;
/// Air between a comment's byline and its text.
const BYLINE_GAP: f32 = theme::space::SM;
/// Air between paragraphs of one comment — the biography's paragraph gap.
const PARA_GAP: f32 = theme::space::MD;
const BODY_TAIL: f32 = theme::space::LG;
/// The text's line pitch — the biography's.
const LEAD: f32 = 40.0;
/// One press of UP/DOWN — the biography's step, for the same overlap.
const STEP: f32 = 200.0;
const FEATHER: f32 = theme::alert::FEATHER;
const RAIL_GAP: f32 = theme::space::MD;
const HINT_KEY: &std::ffi::CStr = c"BACK";
const META_SEP_PAD: f32 = 10.0;
/// How far in a reply sits under the comment it answers.
const ANSWER_INDENT: f32 = 48.0;
/// The air above a reply.
const ANSWER_GAP: f32 = theme::space::MD;
const RISE: f32 = crate::ui::popover::Popover::RISE;

/// The fields [`CommentsPanelScreen`] canonicalises, for the recorder's shape pin: the page is in
/// it for the biography sheet's reason (UP/DOWN here moves nothing else in the app).
pub(crate) const SHAPE: &str = "CommentsPanelScreen{page:usize,scroll:Spring{pos:f32,vel:f32}}";

/// A video's comments, in full. Presented on the video page's own `ModalStack`
/// (`registry::ContentPanel::Comments`), dismissed by BACK; UP/DOWN page the list.
pub(crate) struct CommentsPanelScreen {
    entry: nj_machine::machine::EntryId,
    /// The current page, 1-based; the scroll spring chases it (the biography sheet's rule).
    page: usize,
    scroll: Spring,
}

impl CommentsPanelScreen {
    pub(crate) fn new(entry: nj_machine::machine::EntryId) -> Self {
        Self { entry, page: 1, scroll: Spring::at(0.0) }
    }

    /// UP/DOWN page the viewport. Unclamped here, clamped by [`Self::tick`] — measuring text from
    /// a key handler is what the biography sheet's `step_page` explains it must never do.
    fn step_page(&mut self, sym: c_uint) -> bool {
        let next = match sym {
            SDLK_UP => self.page.saturating_sub(1).max(1),
            SDLK_DOWN => self.page + 1,
            _ => self.page,
        };
        let moved = next != self.page;
        self.page = next;
        moved
    }

    fn tick(&mut self, dt: f32, comments: Option<&Comments>) {
        let (max_scroll, pages) = comments.map(page_state).unwrap_or((0.0, 1));
        self.page = self.page.clamp(1, pages);
        let want = scroll_at(self.page, max_scroll, STEP);
        self.scroll.step(want, crate::ui::consts::K_SCROLL, dt);
        crate::ui::anim::probe("comments.scroll", self.scroll.pos, self.scroll.vel, want, dt);
    }

    fn paint(
        &mut self,
        title: &str,
        comments: &Comments,
        appear: f32,
        measure: &dyn nj_machine::machine::Measure,
        field: Option<&crate::ui::underlay::UnderlayField>,
    ) {
        let slide = RISE * (1.0 - appear);
        let p = Painter::root().alpha(appear).translate(0.0, slide);
        crate::ui::widgets::panel_ground(p, panel_rect(), theme::ALERT_PANEL_RAD, field);
        let c = content_rect();
        draw_head(p, title, comments, c, measure);
        let view = viewport();
        let (max_scroll, pages) = paging(content_h(comments), view.h, STEP);
        let scroll = self.scroll.pos.clamp(0.0, max_scroll);
        let rule = |y: f32| widgets::hairline(p, c.x, y, c.w);
        rule(view.y - theme::space::MD - 1.0);
        rule(view.y + view.h + theme::space::MD);
        draw_list(p, comments, view, scroll, max_scroll);
        widgets::scroll_rail(p, Rect::new(c.x + c.w - widgets::RAIL_W, view.y, widgets::RAIL_W, view.h), self.page, pages);
        draw_foot(p, comments, c, measure);
    }
}

/// The video page's item and its comments, when there are any to show.
fn current<H: crate::screens::registry::MetadataLike>(cx: &nj_machine::machine::Cx<'_, H>) -> Option<(String, Comments)> {
    let d = H::metadata(cx).current()?;
    let comments = crate::peertube::comments::for_item(&d.rk)?;
    Some((d.title.clone(), comments))
}

impl<H: crate::screens::registry::AppLike + crate::screens::registry::MetadataLike> nj_machine::machine::Machine<H> for CommentsPanelScreen {
    type Ev = crate::ui::screen::ScreenEvent<H>;
    fn step(
        &mut self,
        ev: &Self::Ev,
        cx: &nj_machine::machine::Cx<'_, H>,
        fx: &mut nj_machine::machine::Effects<'_, H>,
    ) -> nj_machine::machine::Handled {
        use crate::ui::screen::ScreenEvent;
        use nj_machine::machine::{Edge, Fx, Handled, InputKind, Key, NavOp};
        match ev {
            ScreenEvent::Tick(t) => {
                self.tick(t.dt(), current(cx).as_ref().map(|(_, c)| c));
                Handled::Yes
            }
            ScreenEvent::Input(input) => match input.kind {
                // BACK closes and OK does not: the sheet is entered by OK (the biography sheet's
                // rule, for the same held key).
                InputKind::Key { key: Key::Back, edge: Edge::Down, .. } => {
                    fx.push(Fx::Nav(NavOp::Dismiss(self.entry)));
                    Handled::Yes
                }
                InputKind::Key { sym, edge: Edge::Down | Edge::Repeat, .. } => {
                    if self.step_page(sym as c_uint) {
                        fx.invalidate(nj_machine::present::Provenance::Input);
                    }
                    Handled::Yes
                }
                // Modal: a click must not fall through to the page beneath.
                InputKind::Click { .. } | InputKind::Pointer { .. } => Handled::Yes,
                _ => Handled::No,
            },
            _ => Handled::No,
        }
    }
}

/// No focusable element: the one cursor is a page, as on the biography sheet.
impl<H: crate::screens::registry::AppLike + crate::screens::registry::MetadataLike> crate::ui::screen::Focusable<H> for CommentsPanelScreen {
    fn groups(&self, _cx: &nj_machine::machine::Cx<'_, H>, _out: &mut Vec<crate::ui::screen::GroupSpec>) {}
    fn group_of(&self, _key: &u32, _cx: &nj_machine::machine::Cx<'_, H>) -> Option<nj_machine::machine::GroupId> {
        None
    }
    fn neighbour(
        &self,
        _key: nj_machine::machine::FocusKey<u32>,
        _dir: crate::ui::screen::Dir,
        _cx: &nj_machine::machine::Cx<'_, H>,
    ) -> crate::ui::screen::Step<u32> {
        crate::ui::screen::Step::Edge
    }
    fn place(&self, _key: &u32, _cx: &nj_machine::machine::Cx<'_, H>, _at: crate::ui::screen::At) -> Option<crate::ui::screen::Placed> {
        None
    }
    fn reconcile(&self, want: nj_machine::machine::FocusKey<u32>, _cx: &nj_machine::machine::Cx<'_, H>) -> nj_machine::machine::FocusKey<u32> {
        want
    }
    fn seat(
        &self,
        _g: nj_machine::machine::GroupId,
        _from: crate::ui::screen::Placed,
        _cx: &nj_machine::machine::Cx<'_, H>,
    ) -> nj_machine::machine::FocusKey<u32> {
        nj_machine::machine::FocusKey { entry: self.entry, elem: 0 }
    }
}

impl nj_machine::machine::LogicalState for CommentsPanelScreen {
    fn write(&self, c: &mut nj_machine::machine::Canon) {
        c.u64(self.page as u64).f32(self.scroll.pos).f32(self.scroll.vel);
    }
    fn probe(&self, out: &mut String) {
        out.push_str("comments");
    }
}

impl<H: crate::screens::registry::AppLike + crate::screens::registry::MetadataLike> crate::ui::screen::Screen<H> for CommentsPanelScreen {
    fn name(&self) -> &'static str {
        "comments"
    }
    fn state(&self) -> &dyn nj_machine::machine::LogicalState {
        self
    }
    fn crumb(&self, _cx: &nj_machine::machine::Cx<'_, H>) -> Option<std::borrow::Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut crate::ui::frame::Budget, _cx: &nj_machine::machine::Cx<'_, H>) {}
    /// The PROSE dim, as the biography sheet's: a sheet of reading over a page.
    fn scrim(&self) -> crate::ui::screen::Scrim {
        crate::ui::screen::Scrim::dim(theme::underlay::DIM_PROSE)
    }
    fn draw(&mut self, f: &mut crate::ui::screen::DrawFrame<'_, '_, H>) {
        if nj_gfx::gfx::blur_source_pass() {
            return;
        }
        let Some((title, comments)) = current(f.cx) else { return };
        let appear = f.page_alpha;
        let measure = f.measure;
        let field = f.underlay;
        crate::ui::profile::phase("dt.comments", || self.paint(&title, &comments, appear, measure, field));
    }
    fn render(&self) -> crate::ui::screen::RenderStrategy {
        crate::ui::screen::RenderStrategy::Page
    }
    fn focus_source(&self) -> crate::ui::screen::FocusSource {
        crate::ui::screen::FocusSource::Engine
    }
    fn hit_source(&self) -> crate::ui::screen::HitSource {
        crate::ui::screen::HitSource::Engine
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

// ---- the measured flow ---------------------------------------------------------------------------

fn panel_rect() -> Rect {
    Rect::new((SCR_W - PANEL_W) * 0.5, (SCR_H - PANEL_H) * 0.5, PANEL_W, PANEL_H)
}

/// The content box: `PAD` on three sides, the BACK hint's band at the bottom (the biography
/// sheet's `content_rect`).
fn content_rect() -> Rect {
    let r = panel_rect();
    Rect::new(r.x + PAD, r.y + PAD, r.w - 2.0 * PAD, r.h - PAD - widgets::KeyHint::pad_below())
}

/// The text column's wrap width: the content box less the rail and its air.
fn text_w() -> f32 {
    (content_rect().w - widgets::RAIL_W - RAIL_GAP).max(1.0)
}

/// One paragraph of a comment: one builder for its measure and its draw.
fn para_view(text: &str) -> TextView<'_> {
    TextView::new(text, theme::size::BODY, theme::TEXT_READING).h(theme::alert::TEXT_ALIGN).leading(LEAD)
}

/// A comment's byline: one builder for its measure and its draw.
fn byline_view(text: &str) -> TextView<'_> {
    TextView::new(text, theme::size::CAPTION, theme::TEXT_SECONDARY).h(theme::alert::TEXT_ALIGN).leading(30.0)
}

/// A comment's byline: **`author · date · 3 replies`**, every absent part absent.
pub(crate) fn byline(c: &Comment) -> String {
    let mut runs: Vec<String> = Vec::new();
    if !c.author.trim().is_empty() {
        runs.push(c.author.trim().to_string());
    }
    let date = crate::ui::fmt::pretty_date(c.created.get(..10).unwrap_or(""), 0);
    if !date.is_empty() {
        runs.push(date);
    }
    if c.replies > 0 {
        runs.push(nj_platform::i18n::msg::browse_comments_replies(c.replies));
    }
    runs.join(" \u{b7} ")
}

/// A comment's text, split into paragraphs (blank-line delimited, the biography's rule).
fn paragraphs(text: &str) -> Vec<&str> {
    text.split("\n\n").map(str::trim).filter(|s| !s.is_empty()).collect()
}

fn viewport() -> Rect {
    let c = content_rect();
    let top = c.y + head_h() + theme::space::MD + 1.0 + theme::space::MD;
    let bottom = c.y + c.h - foot_h() - theme::space::MD - 1.0 - theme::space::MD;
    Rect::new(c.x, top, text_w(), (bottom - top).max(0.0))
}

/// The head: eyebrow, title, identity line, on the alert family's head ladder.
fn head_h() -> f32 {
    use nj_machine::machine::Measure;
    theme::alert::EYEBROW_LEAD
        + theme::alert::GAP_EYEBROW_TITLE
        + theme::alert::TITLE_LEAD
        + theme::alert::GAP_TITLE_SUB
        + nj_gfx::text::TtfMeasure.cap_h(theme::size::CAPTION)
}

fn foot_h() -> f32 {
    widgets::KeyHint::height()
}

/// One comment's flowed height at width `w`: its byline, its paragraphs, then its replies read
/// (each [`ANSWER_INDENT`] in, [`ANSWER_GAP`] apart).
fn comment_h(c: &Comment, w: f32) -> f32 {
    let mut h = own_h(c, w);
    for a in &c.answers {
        h += ANSWER_GAP + own_h(a, answer_w(w));
    }
    h
}

/// A comment's own height, its replies left out.
fn own_h(c: &Comment, w: f32) -> f32 {
    let mut h = byline_view(&byline(c)).measure_h(w) + BYLINE_GAP;
    for (i, para) in paragraphs(&c.text).iter().enumerate() {
        if i > 0 {
            h += PARA_GAP;
        }
        h += para_view(para).measure_h(w);
    }
    h
}

/// A reply's wrap width, under a comment of width `w`.
fn answer_w(w: f32) -> f32 {
    (w - ANSWER_INDENT).max(1.0)
}

/// The whole list's flowed height.
fn content_h(comments: &Comments) -> f32 {
    if comments.list.is_empty() {
        return 0.0;
    }
    let w = text_w();
    let gaps = COMMENT_GAP * (comments.list.len() - 1) as f32;
    comments.list.iter().map(|c| comment_h(c, w)).sum::<f32>() + gaps + BODY_TAIL
}

fn page_state(comments: &Comments) -> (f32, usize) {
    paging(content_h(comments), viewport().h, STEP)
}

/// The footer's left-hand line: that these are only the newest, when the video has more.
pub(crate) fn newest_line(comments: &Comments) -> Option<String> {
    let shown = comments.list.len() as i64;
    (shown > 0 && comments.total > shown).then(|| nj_platform::i18n::msg::browse_comments_newest(shown))
}

// ---- draw ----------------------------------------------------------------------------------------

/// Eyebrow (COMMENTS), the video's title, and how many comments it has.
fn draw_head(p: Painter, title: &str, comments: &Comments, c: Rect, measure: &dyn nj_machine::machine::Measure) {
    let mut y = c.y;
    Label::new(nj_platform::i18n::msg::browse_comments_eyebrow_c().as_ptr(), theme::size::CAPTION, theme::TEXT_TERTIARY)
        .bold()
        .h(theme::alert::TEXT_ALIGN)
        .v(VAlign::CapTop)
        .draw(p, Rect::new(c.x, y, c.w, 0.0));
    y += theme::alert::EYEBROW_LEAD + theme::alert::GAP_EYEBROW_TITLE;
    // Elided, not wrapped: a second line would push the reading window down.
    if let Ok(cs) = CString::new(nj_gfx::text::elide_by(title, c.w, false, |t| measure.width_str(t, theme::size::TITLE, true))) {
        Label::new(cs.as_ptr(), theme::size::TITLE, theme::TEXT_PRIMARY)
            .h(theme::alert::TEXT_ALIGN)
            .bold()
            .v(VAlign::CapTop)
            .draw(p, Rect::new(c.x, y, c.w, 0.0));
    }
    y += theme::alert::TITLE_LEAD + theme::alert::GAP_TITLE_SUB;
    let count = nj_platform::i18n::msg::browse_detail_comments_count(comments.total);
    let (cap_top, _) = nj_gfx::text::text_cap_band(theme::size::CAPTION, 0);
    widgets::dotted_run(p, &[count.as_str()], c.x, y - cap_top, theme::size::CAPTION, theme::TEXT_SECONDARY, META_SEP_PAD);
}

/// The scrolling list, clipped to the viewport, each line's glyphs dissolving at an edge with
/// prose beyond it, and comments off the viewport culled (the biography sheet's `draw_bio`).
fn draw_list(p: Painter, comments: &Comments, view: Rect, scroll: f32, max_scroll: f32) {
    if comments.list.is_empty() {
        return;
    }
    let w = text_w();
    let top = (scroll > 0.5).then_some((view.y, view.y + FEATHER));
    let bot = (scroll < max_scroll - 0.5).then_some((view.y + view.h - FEATHER, view.y + view.h));
    p.clip(view);
    let mut y = view.y - scroll;
    let fades = (top, bot);
    for c in &comments.list {
        let h = comment_h(c, w);
        if crate::ui::on_axis(y - view.y, h, view.h, 0.0) {
            let mut yy = y;
            draw_own(p, c, view.x, yy, w, fades);
            yy += own_h(c, w);
            for a in &c.answers {
                yy += ANSWER_GAP;
                let aw = answer_w(w);
                let ah = own_h(a, aw);
                if crate::ui::on_axis(yy - view.y, ah, view.h, 0.0) {
                    draw_own(p, a, view.x + ANSWER_INDENT, yy, aw, fades);
                }
                yy += ah;
            }
        }
        y += h + COMMENT_GAP;
    }
    p.clip_clear();
}

/// The glyph bands where text dissolves at the viewport's top and bottom edges.
type Fades = (Option<(f32, f32)>, Option<(f32, f32)>);

/// One comment's byline and paragraphs at (`x`, `y`), `w` wide (not its replies).
fn draw_own(p: Painter, c: &Comment, x: f32, y: f32, w: f32, (top, bot): Fades) {
    let line = byline(c);
    let by = byline_view(&line).edge_fade(top, bot);
    let mut yy = y;
    by.draw(p, Rect::new(x, yy, w, 0.0));
    yy += by.measure_h(w) + BYLINE_GAP;
    for (i, para) in paragraphs(&c.text).iter().enumerate() {
        if i > 0 {
            yy += PARA_GAP;
        }
        let v = para_view(para).edge_fade(top, bot);
        v.draw(p, Rect::new(x, yy, w, 0.0));
        yy += v.measure_h(w);
    }
}

/// The footer: that only the newest are shown (when so) on the left, how to leave on the right.
fn draw_foot(p: Painter, comments: &Comments, c: Rect, measure: &dyn nj_machine::machine::Measure) {
    let cy = c.y + c.h - foot_h() * 0.5;
    let sz = theme::size::CAPTION;
    if let Some(line) = newest_line(comments) {
        if let Ok(cs) = CString::new(nj_gfx::text::elide_by(&line, c.w * 0.5, false, |t| measure.width_str(t, sz, false))) {
            p.text(cs.as_ptr(), c.x, nj_gfx::text::text_vcenter_y(sz, 0, cy), sz, theme::TEXT_TERTIARY, 0, 0);
        }
    }
    let hint = widgets::KeyHint::translated(nj_platform::i18n::msg::widgets_hint_return("\u{fffc}"), HINT_KEY);
    hint.draw(p, c.x + c.w - hint.width(measure), cy, measure);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(author: &str, created: &str, replies: i64) -> Comment {
        Comment { author: author.into(), created: created.into(), text: "Hello".into(), replies, ..Default::default() }
    }

    #[test]
    fn a_byline_names_the_author_the_day_and_the_replies_with_nothing_blank() {
        let line = byline(&comment("Ana", "2026-12-01T10:00:00.000Z", 3));
        assert!(line.starts_with("Ana \u{b7} "), "{line}");
        assert!(line.ends_with("\u{b7} 3 replies"), "{line}");
        assert_eq!(byline(&comment("Ana", "", 0)), "Ana", "no date, no replies: no separators");
        assert_eq!(byline(&comment("", "", 1)), "1 reply");
    }

    #[test]
    fn the_footer_says_so_only_when_more_are_on_the_instance() {
        let some = Comments { enabled: true, total: 42, list: vec![comment("a", "", 0), comment("b", "", 0)] };
        assert_eq!(newest_line(&some).as_deref(), Some("The newest 2"));
        let all = Comments { total: 2, ..some.clone() };
        assert_eq!(newest_line(&all), None);
        assert_eq!(newest_line(&Comments::default()), None);
    }

    #[test]
    fn paging_moves_by_page_and_never_below_the_first() {
        let mut panel = CommentsPanelScreen::new(nj_machine::machine::EntryId(1));
        assert!(!panel.step_page(SDLK_UP), "already at the top");
        assert!(panel.step_page(SDLK_DOWN));
        assert_eq!(panel.page, 2);
        assert!(panel.step_page(SDLK_UP));
        assert_eq!(panel.page, 1);
    }

    /// A thread's replies read sit under it, narrower: the comment grows by each reply and its air.
    #[test]
    fn a_threads_replies_are_laid_out_under_it_indented() {
        let mut thread = comment("Ana", "2026-12-20T10:00:00Z", 2);
        let alone = comment_h(&thread, 1000.0);
        thread.answers = vec![comment("Bo", "2026-12-21T10:00:00Z", 0), comment("Cy", "2026-12-22T10:00:00Z", 0)];
        let with = comment_h(&thread, 1000.0);
        let replies: f32 = thread.answers.iter().map(|a| ANSWER_GAP + own_h(a, answer_w(1000.0))).sum();
        assert!((with - alone - replies).abs() < 0.01);
        assert_eq!(answer_w(1000.0), 1000.0 - ANSWER_INDENT);
        let counted = nj_platform::i18n::msg::browse_comments_replies(2);
        assert!(byline(&thread).contains(&counted));
        assert!(!byline(&thread.answers[0]).contains(&nj_platform::i18n::msg::browse_comments_replies(0)), "a reply's byline counts nothing");
    }
}
