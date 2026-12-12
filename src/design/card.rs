//! Surfaces in a page (shadcn's `Card`, `Item`, `Separator`).
//!
//! ```ignore
//! Card::new("prefs").child(row).child(Separator::new()).child(row)
//! ```

use super::base::{element, label, under};
use super::{color, geo, shadow};
use gpui::prelude::FluentBuilder;
use gpui::*;

/// A card in a page (`Card`: `card`, `rounded-xl`) on affectUI's frame edge (`shadow::frame`): a
/// group of settings, a tile. It doesn't float, so no drop beyond 1–2pt. Children lay out as the
/// caller says (a column by default).
#[derive(IntoElement)]
pub struct Card { base: Stateful<Div> }
element!(Card, parent);
impl Card {
    pub fn new(id: impl Into<ElementId>) -> Self { Card { base: div().id(id) } }
}
impl RenderOnce for Card {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let g = geo();
        let d = under(self.base, |d| d.bg(color::card()).rounded(px(g.card_r)).shadow(shadow::frame()).flex().flex_col()
            .text_size(px(g.text)).text_color(color::foreground()));
        super::base::Raised(d.into_any_element())
    }
}

/// A rule in a page or a card (`Separator`: 1pt `border`), across by default; `vertical()` stands
/// it up (in a toolbar).
#[derive(IntoElement)]
pub struct Separator { base: Div, vertical: bool }
impl Styled for Separator { fn style(&mut self) -> &mut StyleRefinement { self.base.style() } }
impl Default for Separator { fn default() -> Self { Self::new() } }
impl Separator {
    pub fn new() -> Self { Separator { base: div(), vertical: false } }
    pub fn vertical(mut self) -> Self { self.vertical = true; self }
}
impl RenderOnce for Separator {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let mut d = self.base;
        let caller = std::mem::take(d.style());
        let mut d = d.flex_none().bg(color::border()).when(self.vertical, |d| d.w(px(1.)).h_full()).when(!self.vertical, |d| d.h(px(1.)).w_full());
        d.style().refine(&caller);
        d
    }
}

/// A line in a card (shadcn's `Item`, size default: px-4 py-3.5, gap-3.5; `ItemContent` gap-1 holding
/// `ItemTitle`, text-sm `leading-snug`, and `ItemDescription`, muted caption; `ItemActions` gap-2):
/// the control on the right, or stacked below on narrow panes so wide controls never clip.
#[derive(IntoElement)]
pub struct Item { base: Div, title: SharedString, description: Option<SharedString>, actions: Vec<AnyElement>, stacked: bool }
impl Styled for Item { fn style(&mut self) -> &mut StyleRefinement { self.base.style() } }
impl ParentElement for Item { fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) { self.actions.extend(elements) } }
impl Item {
    pub fn new(title: impl Into<SharedString>) -> Self { Item { base: div(), title: title.into(), description: None, actions: vec![], stacked: false } }
    pub fn description(mut self, s: Option<impl Into<SharedString>>) -> Self { self.description = s.map(Into::into); self }
    pub fn stacked(mut self, on: bool) -> Self { self.stacked = on; self }
}
impl RenderOnce for Item {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let g = geo();
        let Item { base: mut d, title, description, actions, stacked } = self;
        let caller = std::mem::take(d.style());
        let desc_size = crate::theme::ui_font().min(g.text);
        let text = div().min_w_0().when(!stacked, |d| d.flex_1()).when(stacked, |d| d.w_full()).flex().flex_col().gap(px(4.))
            .child(div().text_size(px(g.text)).line_height(px(g.text * 1.4)).font_weight(FontWeight::MEDIUM).text_color(color::foreground()).child(label(title)))
            .when_some(description, |d, s| d.child(div().text_size(px(desc_size)).line_height(px(desc_size * 1.5)).text_color(color::muted_foreground()).child(crate::ui::ui_para(s))));
        let controls = div().flex().flex_wrap().items_center().gap(px(8.))
            .when(!stacked, |d| d.flex_none().justify_end())
            .when(stacked, |d| d.w_full())
            .children(actions);
        let mut d = d.w_full().px(px(g.item_px)).py(px(g.item_py)).flex()
            .when(!stacked, |d| d.items_center().justify_between().gap(px(16.)))
            .when(stacked, |d| d.flex_col().items_start().gap(px(10.)))
            .child(text)
            .child(controls);
        d.style().refine(&caller);
        d
    }
}
