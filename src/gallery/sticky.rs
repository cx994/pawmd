//! 悬浮便签: live instances of the Edge-Docking Sticky Capsule (`crate::sticky_note`)
//! and Bottom-Center Quick Capture Bar (`crate::quick_capture`) for light & dark checking.

use super::*;
use crate::quick_capture::{CaptureMode, render_capture_shell};
use crate::sticky_note::{DockSide, PillTone, render_capsule_pill};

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

    let bezel = |align_right: bool, align_left: bool, pill: Stateful<Div>| {
        div()
            .w(px(280.))
            .h(px(64.))
            .rounded(px(10.))
            .bg(color::muted())
            .overflow_hidden()
            .flex()
            .items_center()
            .when(align_right, |d| d.justify_end())
            .when(align_left, |d| d.justify_start())
            .when(!align_right && !align_left, |d| d.justify_center())
            .child(pill)
    };

    let pills = row()
        .child(item(
            "右贴边 · 最近提醒（116×36）",
            bezel(true, false, render_capsule_pill("g-pill-r", DockSide::Right, PillTone::Due, "15:00", 2, false, 116., 1.).on_click(says(cx, "展开右贴边胶囊"))),
        ))
        .child(item(
            "左贴边 · 逾期警示（142×36）",
            bezel(false, true, render_capsule_pill("g-pill-l", DockSide::Left, PillTone::Overdue, "已逾期 40m", 3, false, 142., 1.).on_click(says(cx, "展开左贴边胶囊"))),
        ))
        .child(item(
            "自由悬浮 · 完整药丸（248×36）",
            bezel(false, false, render_capsule_pill("g-pill-f", DockSide::Float, PillTone::Overdue, "已逾期 40m · 核对透明圆角", 3, false, 248., 1.).on_click(says(cx, "展开悬浮药丸"))),
        ))
        .child(item(
            "贴边 · 清空静默窄签（42×36）",
            bezel(true, false, render_capsule_pill("g-pill-q", DockSide::Right, PillTone::Clear, "", 0, true, 42., 1.).on_click(says(cx, "展开静默窄签"))),
        ))
        .child(item(
            "提交后 · 2.6s 胶囊就地回执",
            bezel(true, false, render_capsule_pill("g-pill-ok", DockSide::Right, PillTone::Receipt, "已记待办 · 18:30", 4, false, 178., 1.).on_click(says(cx, "查看最新待办"))),
        ));

    div()
        .flex()
        .flex_col()
        .gap(px(32.))
        .child(group("底部速记框（Alt+Q，可输入并切换待办 / 便签）", div().py(px(12.)).child(capture_bar)))
        .child(group("1:1 贴边胶囊各形态", pills))
}
