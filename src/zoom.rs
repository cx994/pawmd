//! 放大 / 缩小 / 实际大小 (⌘+ ⌘− ⌘0, Ctrl off the Mac): the note's text size, as Typora
//! zooms only the document, never the sidebar or the bar above it. A step is
//! 外观 › 正文字号 moved (`themes::doc_zoom_step`), so the setting follows and is
//! kept as it is (with the top-level folder in front, W21). The 画板 and the image
//! viewer bind the same keys in their own contexts and keep them.
use crate::app::Workspace;
use crate::themes;
use gpui::*;

actions!(workspace, [ZoomInText, ZoomOutText, ResetTextZoom]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomInText, None),
        KeyBinding::new("cmd-+", ZoomInText, None),
        KeyBinding::new("cmd--", ZoomOutText, None),
        KeyBinding::new("cmd-0", ResetTextZoom, None),
    ]);
}

/// Convert a `Ctrl + wheel` scroll delta into discrete/fractional zoom steps
/// (positive = zoom in, negative = zoom out). A standard discrete mouse notch
/// maps to 1 crisp step regardless of OS scroll-lines multiplier; finer
/// sub-line deltas and trackpad pixel deltas accumulate smoothly.
pub fn wheel_zoom_steps(delta: ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines(l) => {
            if l.y == 0. {
                0.
            } else if l.y.abs() >= 1. {
                l.y.signum()
            } else {
                l.y
            }
        }
        ScrollDelta::Pixels(p) => f32::from(p.y) / 60.,
    }
}

impl Workspace {
    /// One step up (`Some(true)`), down (`Some(false)`) or back to the theme's size (`None`).
    pub fn zoom_text(&mut self, up: Option<bool>, cx: &mut Context<Self>) {
        if let Some(pres) = &self.presentation {
            pres.view.update(cx, |v, cx| v.zoom_step(up, cx));
            return;
        }
        let body = themes::active().num("page.size");
        let pt = themes::doc_size_pt(&crate::settings::prefs().doc_size, body);
        let next = match up { Some(up) => themes::doc_zoom_step(pt, body, up), None => body };
        let pct = (next / body * 100.).round() as u32;
        if next != pt {
            if let Some(ed) = &self.editor {
                ed.update(cx, |e, _| e.start_zoom(pt, next));
            }
            self.set_doc_size_soon(themes::doc_pref_for(next, body), cx);
        }
        match &self.editor {
            Some(ed) => ed.update(cx, |e, cx| e.show_zoom_badge(pct, cx)),
            None => self.show_toast(&format!("{pct}%"), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::wheel_zoom_steps;
    use gpui::{ScrollDelta, point, px};

    #[test]
    fn wheel_zoom_maps_discrete_notches_to_single_steps() {
        assert_eq!(wheel_zoom_steps(ScrollDelta::Lines(point(0., 3.))), 1.);
        assert_eq!(wheel_zoom_steps(ScrollDelta::Lines(point(0., -3.))), -1.);
        assert_eq!(wheel_zoom_steps(ScrollDelta::Lines(point(0., 0.25))), 0.25);
        assert_eq!(wheel_zoom_steps(ScrollDelta::Lines(point(2., 0.))), 0.);
        assert!((wheel_zoom_steps(ScrollDelta::Pixels(point(px(0.), px(60.)))) - 1.).abs() < 1e-5);
        assert!((wheel_zoom_steps(ScrollDelta::Pixels(point(px(0.), px(-30.)))) + 0.5).abs() < 1e-5);
    }
}
