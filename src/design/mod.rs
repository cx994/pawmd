//! PawMD's design system (settled 2026-11-22, docs/design/DESIGN_SYSTEM.md): shadcn/ui (MIT),
//! **Nova's colours** — the Neutral theme, fields on a hairline, `accent` under the pointer, `muted`
//! for what is selected — on **Vega's geometry**: 36pt controls at 8pt corners, 8pt menus over 6pt
//! rows of 32, popovers padded 16, a 40pt table head over 8pt cell padding; all corners hang off one
//! base radius, `R`. Popovers and cards take **affectUI's edge** (MIT, github.com/flohoeller/affectui;
//! `shadow::popover`, `shadow::frame`): one 0.5pt ring and a soft drop, not shadcn's 1px ring over a
//! shadow.
//!
//! Tokens live here; the components built from them in the submodules (docs/design/COMPONENTS.md),
//! all of them live in the 组件库 panel (`crate::gallery`, `pawmd --components`). Every token reads `theme::dark()` when called.
//! shadcn's colours are OKLCH; the hex here is their sRGB.

// A token set: the whole of it is kept, ahead of the components that will use each token.
#![allow(dead_code)]

mod base;
pub mod badge;
pub mod button;
pub mod card;
pub mod control;
pub mod dialog;
pub mod field;
pub mod focus;
pub mod menu;
pub mod scroll;
pub mod status;
pub mod toast;
pub mod toolbar;

// The library's surface, whether or not every piece has a caller yet.
#[allow(unused_imports)]
pub use base::icon;
#[allow(unused_imports)]
pub use badge::{Badge, Kbd, KbdGroup};
#[allow(unused_imports)]
pub use button::{Button, ButtonSize, ButtonVariant};
#[allow(unused_imports)]
pub use card::{Card, Item, Separator};
#[allow(unused_imports)]
pub use toast::{Toast, ToastTone};
#[allow(unused_imports)]
pub use control::{Checkbox, Radio, Segment, Segmented, Slider, Swatch, Switch};
#[allow(unused_imports)]
pub use dialog::{Dialog, DialogFocus, scrim};
#[allow(unused_imports)]
pub use field::{Field, FieldSize, Label, Textarea};
#[allow(unused_imports)]
pub use scroll::ScrollBar;
#[allow(unused_imports)]
pub use status::{Avatar, Notice, Progress, Spinner, StatusDot};
pub use menu::{Align, MenuItem, MenuLabel, MenuSeparator, Popover, beside, menu_has_focus, beside_in, hang, room, sub_hover, sub_move, submenu_area};
pub use toolbar::{ButtonGroup, ButtonGroupSeparator, Toggle, ToggleSize, Toolbar};

use crate::theme::{dark, rgbaf};
use gpui::{BoxShadow, Hsla, point, px, rgb};

/// The warm-stone neutral ramp aligned with the Claude Soft palette.
pub mod neutral {
    pub const N0: u32 = 0xffffff;
    /// oklch(0.9908 0.0013 106.4) — light canvas / sidebar
    pub const N50: u32 = 0xfcfcfb;
    /// oklch(0.9549 0.0013 106.4) — light muted / secondary
    pub const N100: u32 = 0xf0f0ef;
    /// oklch(0.9155 0.0013 106.4) — light border
    pub const N200: u32 = 0xe3e3e2;
    /// oklch(0.8118 0.0152 102.5) — light scrollbar hover
    pub const N300: u32 = 0xc3c2b7;
    /// oklch(0.7245 0.0116 95.2) — dark muted foreground
    pub const N400: u32 = 0xa8a69e;
    /// oklch(0.6233 0.0092 91.5) — light muted foreground
    pub const N500: u32 = 0x898781;
    /// oklch(0.4050 0.0067 95.2) — dark input / scrollbar
    pub const N600: u32 = 0x4a4945;
    /// oklch(0.3676 0.0052 91.5) — dark control hover / accent surface
    pub const N700: u32 = 0x403f3c;
    /// oklch(0.3396 0.0051 106.7) — dark raised surface / popover
    pub const N800: u32 = 0x383835;
    /// oklch(0.2964 0.0036 106.6) — dark canvas
    pub const N900: u32 = 0x2d2d2b;
    /// oklch(0.1867 0 0) — light primary text
    pub const N950: u32 = 0x131313;
}

fn hex(v: u32) -> Hsla { rgb(v).into() }
/// `light` in the light look, `dark` in the dark one.
fn pick(light: u32, dark_v: u32) -> Hsla { hex(if dark() { dark_v } else { light }) }
/// `c / a` in Tailwind: the colour at an opacity.
pub fn alpha(mut h: Hsla, a: f32) -> Hsla { h.a *= a; h }

/// Semantic colours following the Claude Soft palette (warm stone neutrals + terracotta accent).
pub mod color {
    use super::{alpha, hex, neutral::*, pick};
    use crate::theme::dark;
    use gpui::Hsla;

    /// Body text, labels, header names (#131313 light / #f3f2ee dark).
    pub fn foreground() -> Hsla { pick(N950, 0xf3f2ee) }
    /// The page under everything: the note's own ground.
    pub fn background() -> Hsla { crate::theme::Theme::bg_body() }
    /// Raised surfaces: popovers, menus, cards (#ffffff light / #383835 dark).
    pub fn popover() -> Hsla { pick(N0, N800) }
    pub fn card() -> Hsla { popover() }
    /// Primary brand accent: terracotta (#d97757), hover (#c6613f).
    pub fn primary() -> Hsla { pick(0xd97757, 0xd97757) }
    pub fn primary_foreground() -> Hsla { pick(N0, N0) }
    pub fn secondary() -> Hsla { pick(N100, 0x3a3a37) }
    pub fn secondary_foreground() -> Hsla { pick(N950, 0xf3f2ee) }
    /// What is selected (#f0f0ef light / #343432 dark).
    pub fn muted() -> Hsla { pick(N100, 0x343432) }
    /// Captions, icons, row numbers (#898781 light / #a8a69e dark).
    pub fn muted_foreground() -> Hsla { pick(N500, N400) }
    /// Placeholders: `muted-foreground`.
    pub fn placeholder() -> Hsla { muted_foreground() }
    /// Under the pointer; a ghost button that is on (#f0f0ef light / #403f3c dark).
    pub fn accent() -> Hsla { pick(N100, N700) }
    /// A ghost button under the pointer on a raised surface in the dark.
    pub fn accent_hover() -> Hsla { if dark() { alpha(hex(0xf3f2ee), 0.07) } else { accent() } }
    pub fn accent_foreground() -> Hsla { pick(N950, 0xf3f2ee) }
    /// Error / destructive (#d03b3b light / #ec7470 dark).
    pub fn destructive() -> Hsla { pick(0xd03b3b, 0xec7470) }
    /// A destructive row or button fill (#fce6e6 light / #43292a dark).
    pub fn destructive_soft() -> Hsla { pick(0xfce6e6, 0x43292a) }
    /// A destructive button under the pointer.
    pub fn destructive_hover() -> Hsla { alpha(destructive(), if dark() { 0.28 } else { 0.18 }) }
    /// Warning (#a66a00 light / #f2b33d dark).
    pub fn warning() -> Hsla { pick(0xa66a00, 0xf2b33d) }
    /// Text on `warning_soft` (#734500 light / #f5c266 dark).
    pub fn warning_foreground() -> Hsla { pick(0x734500, 0xf5c266) }
    /// A notice that needs attention (#fbeac8 light / #40351f dark).
    pub fn warning_soft() -> Hsla { pick(0xfbeac8, 0x40351f) }
    /// Subtle warm-stone hairline (#e3e3e2 light / #3e3e3a dark).
    pub fn border() -> Hsla { pick(N200, 0x3e3e3a) }
    /// Input border (#e0e0df light / #4a4945 dark).
    pub fn input() -> Hsla { pick(0xe0e0df, N600) }
    /// Keyboard focus and active ring (#c6613f light / #d97757 dark).
    pub fn ring() -> Hsla { pick(0xc6613f, 0xd97757) }

    /// A field's fill (#ffffff light / #323230 dark `surface`).
    pub fn field() -> Hsla { pick(N0, 0x323230) }
    /// A field under the pointer (#ffffff light / #363633 dark `toolbarControl`).
    pub fn field_hover() -> Hsla { pick(N0, 0x363633) }
    /// `muted/50`: a table row under the pointer.
    pub fn muted_half() -> Hsla { alpha(muted(), 0.5) }
    /// Primary button under the pointer (#c6613f).
    pub fn primary_hover() -> Hsla { pick(0xc6613f, 0xc6613f) }
    /// The secondary button under the pointer: `secondary` mixed 5% toward `foreground`.
    pub fn secondary_hover() -> Hsla { let mut h = secondary(); h.l = h.l * 0.95 + foreground().l * 0.05; h }
    /// `ring/35`: the focus halo round a field with the keyboard in it.
    pub fn focus_ring() -> Hsla { alpha(ring(), 0.35) }
    /// An off switch's track.
    pub fn switch_off() -> Hsla { input() }
    /// A disabled control's text.
    pub fn disabled() -> Hsla { alpha(muted_foreground(), 0.5) }
    /// Overlay under a dialog: `black/10`.
    pub fn overlay() -> Hsla { crate::theme::rgbaf(0, 0, 0, 0.1) }
}

/// The option colours of 单选 / 多选 (shadcn has none; ours): Tailwind's 200 fill under its 800
/// text, its 950 at 60% under the 400 / 500 in the dark.
pub mod chip {
    use super::{alpha, dark, hex};
    use gpui::Hsla;

    /// (light fill, light text, dark fill, dark fill opacity, dark text)
    pub struct Chip(pub u32, pub u32, pub u32, pub f32, pub u32);
    pub const BLUE: Chip = Chip(0xbedbff, 0x193cb8, 0x162456, 0.6, 0x8ec5ff);
    pub const LIME: Chip = Chip(0xd8f999, 0x3c6300, 0x192e03, 0.6, 0x7ccf00);
    pub const YELLOW: Chip = Chip(0xfff085, 0x894b00, 0x432004, 0.6, 0xf0b100);
    pub const ORANGE: Chip = Chip(0xffd6a7, 0x9f2d00, 0x441306, 0.6, 0xff6900);
    // rose-400 in the dark, not the 500 (#ff2056 read 4.4:1 on its fill), the same hue
    pub const ROSE: Chip = Chip(0xffccd3, 0xa50036, 0x4d0218, 0.6, 0xff637e);
    pub const PINK: Chip = Chip(0xfccee8, 0xa3004c, 0x510424, 0.6, 0xfb64b6);
    pub const PURPLE: Chip = Chip(0xe9d4ff, 0x6e11b0, 0x3c0366, 0.6, 0xc27aff);
    pub const CYAN: Chip = Chip(0xa2f4fd, 0x005f78, 0x053345, 0.6, 0x00d3f2);
    pub const SKY: Chip = Chip(0xb8e6fe, 0x00598a, 0x052f4a, 0.6, 0x00bcff);
    pub const ALL: [&Chip; 9] = [&BLUE, &LIME, &YELLOW, &ORANGE, &ROSE, &PINK, &PURPLE, &CYAN, &SKY];

    /// The `i`th colour (0–8), (fill, text).
    pub fn colors(i: usize) -> (Hsla, Hsla) {
        let c = ALL[i];
        if dark() { (alpha(hex(c.2), c.3), hex(c.4)) } else { (hex(c.0), hex(c.1)) }
    }
    /// The grey option: `secondary` under `muted-foreground`.
    /// In the light its text a step darker than `muted-foreground` (#737373 read 4.35:1 on `secondary`).
    pub fn neutral() -> (Hsla, Hsla) { (super::color::secondary(), if dark() { super::color::muted_foreground() } else { hex(0x6b6b6b) }) }
}

/// A menu's width: one of three, as shadcn sets each DropdownMenuContent by hand (`w-56`, `w-64`,
/// `w-72`), never its content's, so a menu is as wide in every language. A label too long is cut
/// with an ellipsis; a description wraps to two lines.
pub mod menu_w {
    /// Row and context menus, submenus, short pickers.
    pub const SM: f32 = 224.;
    /// Menus whose rows carry a description or a shortcut, and the editor's block menus.
    pub const MD: f32 = 256.;
    /// The roomiest menus.
    pub const LG: f32 = 288.;
}

/// Corner radii past the `R` steps.
pub mod radius {
    /// Badges and switches (`rounded-4xl` / `rounded-full`).
    pub const PILL: f32 = 999.;
}

/// Type sizes (Tailwind's text-sm / text-xs).
pub mod text {
    pub const SM: f32 = 14.;
    pub const SM_LINE: f32 = 20.;
    pub const XS: f32 = 12.;
    pub const XS_LINE: f32 = 16.;
}

/// The geometry every component sizes itself by.
pub struct Geo {
    /// Body text and its small size.
    pub text: f32,
    pub text_xs: f32,
    /// Buttons: height, corners, side padding; the small (h-8) one.
    pub button_h: f32,
    pub button_r: f32,
    pub button_px: f32,
    pub button_sm_h: f32,
    /// Form fields and select triggers; the small ones (search boxes, panel values).
    pub field_h: f32,
    pub field_r: f32,
    pub field_sm_h: f32,
    pub field_sm_r: f32,
    pub field_px: f32,
    /// Multi-line boxes.
    pub area_r: f32,
    pub area_pad: f32,
    /// Menus: corners, padding; rows: height, corners, side padding, icon gap; a rule's inset.
    pub menu_r: f32,
    pub menu_pad: f32,
    pub menu_row_h: f32,
    pub menu_row_r: f32,
    pub menu_row_px: f32,
    pub menu_gap: f32,
    pub rule_inset: f32,
    /// Sidebar rows: the gap between them (the tree's, and the nav's above it), so a selected row
    /// and a hovered one beside it never touch.
    pub sidebar_gap: f32,
    /// Popovers holding a form: padding, gap between fields, a label over its field.
    pub popover_pad: f32,
    pub popover_gap: f32,
    /// Between the lines of a filter / sort panel.
    pub panel_gap: f32,
    pub label_gap: f32,
    /// Between a settings page's sections (a caption and its card): shadcn's settings forms, `gap-8`.
    pub section_gap: f32,
    /// Dialogs: corners, padding, the gap between header, body and footer.
    pub dialog_r: f32,
    pub dialog_pad: f32,
    pub dialog_gap: f32,
    /// Badges (option tags).
    pub badge_h: f32,
    pub badge_r: f32,
    pub badge_px: f32,
    pub checkbox: f32,
    pub checkbox_r: f32,
    pub switch_w: f32,
    pub switch_h: f32,
    pub thumb: f32,
    /// Toolbar buttons and icon buttons; their corners.
    pub tool_h: f32,
    pub tool_r: f32,
    /// A segmented control: height, inner padding, corners.
    pub seg_h: f32,
    pub seg_pad: f32,
    pub seg_r: f32,
    /// The grid: head, the two short row heights, cell padding, a table-in-a-page's corners.
    pub table_head: f32,
    pub row_short: f32,
    pub row_medium: f32,
    pub cell_px: f32,
    pub frame_r: f32,
    /// Cards in a page; a line in one (`Item`): least height, padding.
    pub card_r: f32,
    pub item_h: f32,
    pub item_px: f32,
    pub item_py: f32,
    /// Toasts: corners and padding; tooltips: corners and padding.
    pub toast_r: f32,
    pub toast_px: f32,
    pub toast_py: f32,
    pub tip_r: f32,
    pub tip_px: f32,
    pub tip_py: f32,
    /// The add-record line, the 统计 bar, a 分组 header.
    pub add_row_h: f32,
    pub footer_h: f32,
    pub group_h: f32,
}

/// The base radius (`--radius`, 0.625rem). Vega's corners all hang off it — `rounded-sm` R−4,
/// `rounded-md` R−2, `rounded-lg` R, `rounded-xl` R+4. To round the look (wanted in time), move a
/// component up a step, as Maia does (`R - 2.` → `R + 2.`), keeping inner = outer − padding; raising
/// `R` only scales every corner alike.
// Experiment 2026-11-23 (maintainer): R 12 with continuous corners (GPUI patch 0047); 14 tried first.
pub const R: f32 = 12.;

/// Vega's sizes (style-vega.css, measured on ui.shadcn.com/create): 36pt controls at `rounded-md`,
/// px-2.5; menus `rounded-md` p-1 over `rounded-sm` rows of px-2 py-1.5; popovers p-4 gap-4; dialogs
/// `rounded-xl` p-6 gap-6; tables h-10 heads over p-2 cells; cards `rounded-xl`.
pub const G: Geo = Geo {
    text: text::SM, text_xs: text::XS,
    button_h: 36., button_r: R - 2., button_px: 10., button_sm_h: 32.,
    field_h: 36., field_r: R - 2., field_sm_h: 32., field_sm_r: R - 2., field_px: 10.,
    area_r: R - 2., area_pad: 10.,
    menu_r: R - 2., menu_pad: 4., menu_row_h: 32., menu_row_r: R - 4., menu_row_px: 8., menu_gap: 8., rule_inset: 12., sidebar_gap: 1.,
    popover_pad: 16., popover_gap: 16., panel_gap: 8., label_gap: 8., section_gap: 32.,
    dialog_r: R + 4., dialog_pad: 24., dialog_gap: 24.,
    badge_h: 20., badge_r: radius::PILL, badge_px: 8.,
    checkbox: 16., checkbox_r: 4., switch_w: 32., switch_h: 18.4, thumb: 16.,
    tool_h: 28., tool_r: R - 2.,
    seg_h: 36., seg_pad: 3., seg_r: R,
    table_head: 40., row_short: 36., row_medium: 44., cell_px: 8., frame_r: R + 4., card_r: R + 4., item_h: 48., item_px: 16., item_py: 14.,
    toast_r: R + 8., toast_px: 16., toast_py: 16., tip_r: R - 2., tip_px: 12., tip_py: 6.,
    add_row_h: 36., footer_h: 40., group_h: 36.,
};

/// Touch (iPhone and iPad): the HIG's 44pt targets and 17pt body text.
pub const fn touch() -> bool { cfg!(target_os = "ios") }

/// `G` for touch: controls, fields, menu rows and tools 44pt tall, text 17pt.
pub const T: Geo = Geo {
    text: 17., text_xs: 13.,
    button_h: 44., button_sm_h: 44., field_h: 44., field_sm_h: 40., menu_row_h: 44., tool_h: 44., seg_h: 40.,
    ..G
};

/// How far a page's own surface sits in from the pane under the header, on the sides and at the
/// foot: the header's margin round its buttons, so the surface lines up with them. At the top it
/// starts at the header's foot (that margin is already above it). The 数据库's sheet and the board's
/// floating controls (menu, tool bar, styles panel, zoom, help) both keep to it.
pub const PAGE_INSET: f32 = (crate::app::HEADER_H - crate::app::HEADER_ACTIONS_H) / 2.;

/// The geometry (a function, so a later density or step-up can choose): `T` on touch.
pub fn geo() -> &'static Geo { if touch() { &T } else { &G } }

/// Shadows (Tailwind's, and affectUI's for floating things), each heavier in the dark look so it
/// still reads. One ladder of elevation (docs/design/DESIGN_SYSTEM.md, 阴影层级): 0 flat (`plane`'s
/// edge only), 1 resting (`xs`, `sm`, `rest`, `frame`, `sheet`), 2 lifted for a moment (`toast`),
/// 3 floating (`popover`), 4 modal (`dialog`); `sticky` apart.
pub mod shadow {
    use super::*;

    fn drop(a: f32, y: f32, blur: f32, spread: f32) -> BoxShadow {
        let a = if dark() { (a * 3.).min(0.6) } else { a };
        BoxShadow { color: rgbaf(0, 0, 0, a), offset: point(px(0.), px(y)), blur_radius: px(blur), spread_radius: px(spread), inset: false }
    }
    fn s(c: Hsla, y: f32, blur: f32, spread: f32) -> BoxShadow { BoxShadow { color: c, offset: point(px(0.), px(y)), blur_radius: px(blur), spread_radius: px(spread), inset: false } }
    /// affectUI's edge: a ring of `c`, `w` wide, drawn by the shadow.
    pub fn ring(c: Hsla, w: f32) -> BoxShadow { s(c, 0., 0., w) }
    /// shadow-xs: fields and outline buttons. None in the dark look, where those are translucent
    /// (`input/30`) and GPUI would paint the shadow through them.
    pub fn xs() -> Vec<BoxShadow> { if dark() { vec![] } else { rest() } }
    /// Level 1 on an opaque face, so kept in the dark look: shadow-xs (file cards, the inline
    /// button at rest, the app's icon).
    pub fn rest() -> Vec<BoxShadow> { vec![drop(0.05, 1., 2., 0.)] }
    /// Level 1, a loose sheet on a page (a folder page's document cards, a table's full pane): the
    /// faintest lift, cast from a box inset as the folder card's shadow is; the sheet draws its own
    /// squircle hairline, so no ring.
    pub fn sheet() -> Vec<BoxShadow> { vec![drop(0.035, 8., 22., -2.)] }
    /// Level 0: the note plane's left edge over the sidebar, a faint shade cast leftward so the two
    /// read as layers (the plane meets the window's other edges, where nothing shows).
    pub fn plane() -> Vec<BoxShadow> {
        let mut v = vec![drop(0.012, 0., 1., 0.), drop(0.014, 0., 6., 0.)];
        v[1].offset.x = px(-1.);
        v
    }
    /// shadow-sm: the picked segment of a segmented control.
    pub fn sm() -> Vec<BoxShadow> { if dark() { vec![] } else { vec![drop(0.1, 1., 3., 0.), drop(0.1, 1., 2., -1.)] } }
    /// A card's edge (a table in a page): a 10% hairline 0.5pt wide (Vega's card ring,
    /// `ring-foreground/10`, drawn like affectUI's) and a 1–2pt drop. GPUI paints the shadow under the
    /// card, so the card needs its own opaque ground.
    pub fn frame() -> Vec<BoxShadow> {
        if dark() { return vec![ring(rgbaf(255, 255, 255, 0.12), 0.5), s(rgbaf(0, 0, 0, 0.4), 1., 2., 0.)]; }
        vec![ring(rgbaf(0, 0, 0, 0.10), 0.5), s(rgbaf(0, 0, 0, 0.1), 1., 1., -1.), s(rgbaf(0, 0, 0, 0.05), 1., 2., 0.)]
    }
    /// Level 2, lifted for a moment (a toast, a card or row being dragged, the inline button under
    /// the pointer): the popover's ring over a drop about half as deep and wide.
    pub fn toast() -> Vec<BoxShadow> {
        if dark() { return vec![ring(rgbaf(255, 255, 255, 0.14), 0.5), s(rgbaf(0, 0, 0, 0.42), 4., 12., -2.), s(rgbaf(0, 0, 0, 0.25), 1., 3., 0.)]; }
        vec![ring(rgbaf(0, 0, 0, 0.08), 0.5), s(rgbaf(0, 0, 0, 0.10), 4., 12., -2.), s(rgbaf(0, 0, 0, 0.06), 1., 3., 0.)]
    }
    /// Level 3, affectUI's `--aui-shadow-popover` (menus, popovers, floating panels): a 0.5pt ring and a soft drop
    /// read as one crisp edge, where Nova's `ring-foreground/10` border over shadow-md read as two.
    pub fn popover() -> Vec<BoxShadow> {
        if dark() { return vec![ring(rgbaf(255, 255, 255, 0.14), 0.5), s(rgbaf(0, 0, 0, 0.6), 12., 32., -8.)]; }
        vec![ring(rgbaf(0, 0, 0, 0.08), 0.5), s(rgbaf(0, 0, 0, 0.14), 8., 24., -6.), s(rgbaf(0, 0, 0, 0.06), 2., 6., -2.)]
    }
    /// A frozen column's edge over the columns scrolled under it (飞书's): shadow-sm turned to the
    /// right (`0 1px 3px / 0 1px 2px -1px`, black 10%), on an element at that edge.
    pub fn sticky() -> Vec<BoxShadow> {
        let side = |a: f32, x: f32, blur: f32, spread: f32| { let mut d = drop(a, 0., blur, spread); d.offset.x = px(x); d };
        vec![side(0.1, 1., 3., 0.), side(0.1, 1., 2., -1.)]
    }
    /// Level 4, a dialog: the popover's edge over a deeper drop (it sits over a dimmed window).
    pub fn dialog() -> Vec<BoxShadow> {
        if dark() { return vec![ring(rgbaf(255, 255, 255, 0.14), 0.5), s(rgbaf(0, 0, 0, 0.6), 24., 48., -12.)]; }
        vec![ring(rgbaf(0, 0, 0, 0.08), 0.5), s(rgbaf(0, 0, 0, 0.18), 24., 48., -12.), s(rgbaf(0, 0, 0, 0.06), 4., 12., -4.)]
    }
}
