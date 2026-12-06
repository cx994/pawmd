//! 悬浮便签: live instances of the Edge-Docking Sticky Capsule (`crate::sticky_note`)
//! and Bottom-Center Quick Capture Bar (`crate::quick_capture`) for light & dark checking.

use super::*;
use crate::quick_capture::{CaptureMode, render_capture_shell};
use crate::sticky_note::{SlotState, master_face, retracted_pill, slot_row};

type Cx<'a> = Context<'a, Gallery>;

pub fn sticky(g: &mut Gallery, _w: &mut Window, cx: &mut Cx) -> Div {
    let mode = if g.is(("qc-mode", 0)) { CaptureMode::Note } else { CaptureMode::Todo };
    let raw = g.inputs.capture.read(cx).text.trim().to_string();
    let has_text = !raw.is_empty();
    let time_chip = if mode == CaptureMode::Todo && has_text && !g.is(("qc-no-time", 0)) {
        let now_ms = crate::time::now_ms() as i64;
        fdl_core::tasks::extract_natural_reminder(&raw, now_ms).1.map(|r| {
            let (_, _, _, h, m) = crate::time::civil(r.expire.max(0) as u64 / 1000);
            format!("{h:02}:{m:02}")
        })
    } else {
        None
    };

    let capture_bar = render_capture_shell(
        "g-qc-bar",
        mode,
        if MIRROR.with(|m| m.get()) {
            t(if raw.is_empty() { "输入待办，如 18:30 发会议纪要…" } else { &raw }).into_any_element()
        } else {
            g.inputs.capture.clone().into_any_element()
        },
        has_text,
        time_chip,
        tap(cx, |g, _, _| g.flip(("qc-mode", 0))),
        tap(cx, |g, _, _| { g.on.insert(("qc-no-time", 0)); }),
        cx.listener(|g, _, _, cx| {
            let txt = g.inputs.capture.read(cx).text.trim().to_string();
            g.inputs.capture.update(cx, |f, cx| f.set_text("", cx));
            g.on.remove(&("qc-no-time", 0));
            g.say(format!("已速记：{txt}"), cx);
        }),
    );

    let folded = g.is(("rail-folded", 0));
    let mini = row()
        .child(item("收起态 · 常规提醒（24×60）", retracted_pill("g-mini-amber", false, true, false).on_click(says(cx, "展开胶囊"))))
        .child(item("收起态 · 逾期警示（24×60）", retracted_pill("g-mini-red", true, true, false).on_click(says(cx, "展开逾期胶囊"))))
        .child(item("收起态 · 静默空闲（24×60）", retracted_pill("g-mini-quiet", false, false, false).on_click(says(cx, "展开静默胶囊"))));
    let pills = div().w(px(194.)).flex().flex_col().rounded_l(px(14.)).overflow_hidden().border_1().border_color(color::border()).bg(color::popover())
        .child(div().h(px(38.)).px(px(6.)).flex().items_center().border_b_1().border_color(color::border())
            .child(master_face("15:00".into(), 2, if folded { 3 } else { 0 }, false, false)
                .on_click(tap(cx, |g, _, _| g.flip(("rail-folded", 0))))))
        .when(!folded, |d| d
            .child(slot_row("g-rail-docked", "demo-docked", "已收回胶囊".into(), "写一点，再弹出到桌面", None, 0, SlotState::Docked, false))
            .child(slot_row("g-rail-desktop", "demo-desktop", "已在桌面".into(), "下一项任务", Some(i64::MAX), 2, SlotState::OnDesktop, false))
            .child(slot_row("g-rail-hidden", "demo-hidden", "桌面已隐藏".into(), "固定但暂不可见", None, 0, SlotState::Hidden, false)));

    div()
        .flex()
        .flex_col()
        .gap(px(32.))
        .child(group("底部速记框（Alt+Q，可输入并切换待办 / 便签）", div().py(px(12.)).child(capture_bar)))
        .child(group("贴边胶囊 · 收起态（Kitty 竖向微胶囊）", mini))
        .child(group("贴边胶囊 · 展开态（圆角队列）", pills))
}
