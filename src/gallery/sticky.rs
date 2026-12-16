//! 悬浮便签: live instances of the Edge-Docking Sticky Capsule (`crate::sticky_note`),
//! Bottom-Center Quick Capture Bar (`crate::quick_capture`), Reminder Alert row,
//! To-do row, and Sticky Card for light & dark checking.

use super::*;
use crate::capsule_scheduler::DockSide;
use crate::design::Card;
use crate::quick_capture::{CaptureMode, render_capture_shell};
use crate::reminder_alert::render_alert_row;
use crate::reminder_service::DueAlert;
use crate::stickies_view::render_sticky_card;
use crate::sticky_note::{SlotState, StatusTone, edge_micro_tab, floating_pill, status_tone_color, sticky_accent};
use crate::todos_view::render_todo_row;
use crate::ui::TipExt;
use fdl_core::model::{InlineReminder, TodoReminderItem};
use fdl_core::tasks::MINUTE_MS;

type Cx<'a> = Context<'a, Gallery>;

pub fn sticky(g: &mut Gallery, _w: &mut Window, cx: &mut Cx) -> Div {
    let now_ms = crate::time::now_ms() as i64;
    let mode = if g.is(("qc-mode", 0)) { CaptureMode::Note } else { CaptureMode::Todo };
    let raw = g.inputs.capture.read(cx).text.trim().to_string();
    let has_text = !raw.is_empty();
    let time_chip = if mode == CaptureMode::Todo && has_text && !g.is(("qc-no-time", 0)) {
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
        None,
        tap(cx, |g, _, _| g.flip(("qc-mode", 0))),
        tap(cx, |g, _, _| { g.on.insert(("qc-no-time", 0)); }),
        cx.listener(|g, _, _, cx| {
            let txt = g.inputs.capture.read(cx).text.trim().to_string();
            g.inputs.capture.update(cx, |f, cx| f.set_text("", cx));
            g.on.remove(&("qc-no-time", 0));
            g.say(format!("已速记：{txt}"), cx);
        }),
    );

    let peek = if g.is(("rail-peek", 0)) { 1. } else { 0. };
    let dark = crate::theme::dark();
    let (note_green, _) = sticky_accent("demo-docked", dark);
    let (note_purple, _) = sticky_accent("demo-hidden", dark);
    let mini = row()
        .child(item("贴边微胶囊 · 今日到期（10×36）", edge_micro_tab("g-mini-amber", DockSide::Right, status_tone_color(StatusTone::Today, false), None, peek, 100)
            .on_click(tap(cx, |g, _, _| g.flip(("rail-peek", 0))))))
        .child(item("贴边微胶囊 · 逾期警示（10×36）", edge_micro_tab("g-mini-red", DockSide::Right, status_tone_color(StatusTone::Urgent, false), None, peek, 100)
            .on_click(tap(cx, |g, _, _| g.flip(("rail-peek", 0))))))
        .child(item("贴边微胶囊 · 独立便签 A（探出 13×36）", edge_micro_tab("g-mini-note-a", DockSide::Right, note_green, Some(status_tone_color(StatusTone::Today, false)), 1., 100)
            .on_click(says(cx, "打开便签 A 胶囊"))))
        .child(item("贴边微胶囊 · 独立便签 B（左贴边）", edge_micro_tab("g-mini-note-b", DockSide::Left, note_purple, None, peek, 100)
            .on_click(says(cx, "打开便签 B 胶囊"))));
    let pills = row()
        .child(item("悬浮胶囊 · 总览（136×28）", floating_pill("g-float-master", status_tone_color(StatusTone::Today, false), false, "17:30 合并补丁".into(), 8, None, false, 100)
            .on_click(says(cx, "打开总览预览"))))
        .child(item("悬浮胶囊 · 独立便签（激活态）", floating_pill("g-float-note", note_green, true, "周会纪要与行动项".into(), 3, Some(status_tone_color(StatusTone::Today, false)), true, 100)
            .on_click(says(cx, "切换便签预览"))))
        .child(item("悬浮胶囊 · 分类待办（双竖线）", crate::sticky_note::floating_pill_marked("g-float-cat", note_purple, crate::sticky_note::CapsuleMark::Category, "#工作".into(), 5, Some(status_tone_color(StatusTone::Urgent, false)), false, 100)
            .on_click(says(cx, "打开分类待办预览"))))
        .child(item("悬浮胶囊 · 半透明（80%）", floating_pill("g-float-alpha", note_purple, true, "灵感速记".into(), 0, None, false, 80)
            .on_click(says(cx, "打开半透明胶囊"))));

    let alert_sample = DueAlert {
        key: "demo|1|0".into(),
        item: TodoReminderItem {
            top: "t".into(),
            doc_id: "demo".into(),
            doc_title: "周会纪要".into(),
            block_ref: "#1~demo".into(),
            text: "发给设计团队确认交互稿并跟进评审意见".into(),
            is_todo: true,
            done: false,
            reminder: Some(InlineReminder { expire: now_ms - 12 * MINUTE_MS, notify: now_ms - 12 * MINUTE_MS, should_notify: true, whole_day: false, repeat: None }),
            context: Default::default(),
        },
        effective_notify_ms: now_ms - 12 * MINUTE_MS,
        nag_count: 2,
    };
    let alert_preview = Card::new("g-alert-card").w(px(440.)).overflow_hidden().child(render_alert_row(
        900,
        &alert_sample,
        now_ms,
        says(cx, "提醒：已完成"),
        {
            let this = cx.weak_entity();
            move |label, _, _, cx| {
                let msg = format!("提醒：推迟 {label}");
                let _ = this.update(cx, |g, cx| g.say(msg, cx));
            }
        },
        says(cx, "提醒：跳到原文"),
        says(cx, "提醒：已忽略"),
    ));

    let todo_done = g.is(("g-todo-done", 0));
    let todo_sample = TodoReminderItem {
        top: "t".into(),
        doc_id: "demo".into(),
        doc_title: "待办收件箱".into(),
        block_ref: "#2~demo".into(),
        text: "整理发布说明与亮暗主题截图".into(),
        is_todo: true,
        done: todo_done,
        reminder: Some(InlineReminder { expire: now_ms + 45 * MINUTE_MS, notify: now_ms + 45 * MINUTE_MS, should_notify: true, whole_day: false, repeat: None }),
        context: Default::default(),
    };
    let todo_preview = Card::new("g-todo-card").w(px(520.)).overflow_hidden().child(render_todo_row(
        901,
        &todo_sample,
        now_ms,
        tap(cx, |g, _, _| g.flip(("g-todo-done", 0))),
        says(cx, "待办：跳到原文"),
        says(cx, "待办：推迟 1 小时"),
        says(cx, "待办：推迟到明早 09:00"),
        says(cx, "待办：已清除提醒"),
    ));

    let card_pinned = !g.is(("g-stk-unpinned", 0));
    let card_preview = div().w(px(360.)).child(render_sticky_card(
        "g-demo".into(),
        "demo-desktop",
        "今日灵感便签".into(),
        vec!["确认待办反馈与撤销链路".into(), "核对组件库浅色/深色对比".into()],
        true,
        Some("项目 / 备忘".into()),
        true,
        Some((1, 3)),
        card_pinned.then_some(SlotState::OnDesktop),
        card_pinned,
        says(cx, "便签：打开编辑"),
        tap(cx, |g, _, _| g.flip(("g-stk-unpinned", 0))),
        vec![
            Button::ghost("g-stk-focus").sized(ButtonSize::Xs).icon(SlotState::OnDesktop.glyph())
                .opacity(0.).group_hover("stk-card-grp-g-demo", |s| s.opacity(1.))
                .tip("聚焦桌面便签", None).on_click(says(cx, "便签：聚焦")).into_any_element(),
            Button::ghost("g-stk-fold").sized(ButtonSize::Xs).icon(SlotState::Docked.glyph())
                .opacity(0.).group_hover("stk-card-grp-g-demo", |s| s.opacity(1.))
                .tip("收回胶囊", None).on_click(says(cx, "便签：收回胶囊")).into_any_element(),
        ],
    ));

    div()
        .flex()
        .flex_col()
        .gap(px(32.))
        .child(group("底部速记框（Alt+Q，可输入并切换待办 / 便签）", div().py(px(12.)).child(capture_bar)))
        .child(group("贴边多胶囊 · 统一材质微胶囊（10×36，4px 堆叠间距，点击切换 13×36 探出态）", mini))
        .child(group("悬浮多胶囊 · 紧凑单行胶囊（136×28，6px 堆叠间距）", pills))
        .child(group("强提醒弹窗行（Tab 可达推迟与定位）", div().child(alert_preview)))
        .child(group("待办聚合行（焦点/悬停显现操作）", div().child(todo_preview)))
        .child(group("便签夹内的收录开关", div().w(px(224.)).child(crate::design::Popover::new("g-sticky-menu").menu()
            .child(crate::design::MenuItem::new("g-sticky-locked").label("加入便签").icon("sticky-note").description("位于便签夹").checked(true).disabled(true)))))
        .child(group("便签管理卡片（统一 SlotState 图标与标签）", card_preview))
}
