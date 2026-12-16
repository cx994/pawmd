use super::*;
use query::{Asset, Judgment, Kind, Round, State};

fn status(j: &Judgment) -> Badge {
    match j.state {
        State::Review => Badge::colored(tr("待复核", "Review"), (color::warning_soft(), color::warning_foreground())),
        State::Replaced => Badge::outline(tr("历史 · 已取代", "History · Replaced")),
        State::Active => Badge::new(tr("当前", "Current")),
    }
}

fn role(s: Option<&String>) -> &'static str {
    match s.map(String::as_str) {
        Some("baseline" | "基线") => tr("基线", "Baseline"),
        Some("candidate" | "候选" | "主结果") => tr("候选", "Candidate"),
        Some("guard" | "护栏") => tr("护栏", "Guard"),
        _ => tr("依据", "Evidence"),
    }
}

impl Research {
    fn trace(id: &str, index: usize, cx: &mut Context<Self>) -> Button {
        let rid = id.to_owned();
        Button::outline(("trace", index)).label(tr("查看依据", "Trace evidence")).icon_end("chevron-right")
            .on_click(cx.listener(move |w, _, _, cx| { w.round = Some(rid.clone()); w.show(Page::Rounds, cx); }))
    }

    pub(super) fn now(&self, o: &Overview, cx: &mut Context<Self>) -> Div {
        let mut body = column();
        let mut lead = None;
        for (i, p) in o.pending.iter().enumerate() {
            let link = p.id.strip_prefix("memory/").unwrap_or(&p.id);
            let (rid, jid) = link.split_once('/').unwrap_or((link, ""));
            let round = o.round(rid);
            let j = round.and_then(|r| r.judgments.iter().find(|j| j.id == jid));
            let memory = p.kind == "memory" || p.id.starts_with("memory/");
            let label = if memory { tr("短记忆需核对", "Check memory") }
                else if j.is_some_and(|j| j.state == State::Review) { tr("判断待复核", "Review required") }
                else { tr("资料需核对", "Check source") };
            if i == 0 {
                lead = round;
                body = body.child(heading(round.map_or_else(|| label.to_owned(), |r| r.question.clone())));
            }
            let mut item = column().gap(px(8.)).rounded(px(design::R)).bg(color::warning_soft()).p(px(17.))
                .child(row().child(div().font_weight(FontWeight::SEMIBOLD).text_color(color::warning_foreground()).child(label))
                    .child(muted(p.id.clone())));
            if !memory && let Some(j) = j {
                let prior = match j.kind { Kind::Decision => tr("原决定", "Prior decision"), Kind::Suggestion => tr("原建议", "Prior suggestion") };
                item = item.child(title(format!("{prior} · {}", j.text)));
            }
            item = item.child(p.reason.clone());
            if let Some(r) = round {
                let anchor = j.map_or_else(|| link.to_string(), |j| j.anchor(link));
                item = item.child(row().mt(px(4.)).child(Self::trace(&r.id, i, cx))
                    .child(Self::annotate(("pending-note", i), anchor, cx)));
            }
            body = body.child(item);
        }
        if o.reviews() > 0 {
            body = body.child(muted(tr("确认取代关系后，在 Home 记录并刷新。个人待办不会改变复核状态。", "Record a confirmed replacement in Home, then refresh. Personal tasks never resolve a review.")));
        }
        if let Some(r) = lead.or_else(|| o.rounds.first()) {
            if o.pending.is_empty() { body = body.child(heading(r.question.clone())); }
            body = body.child(row().mt(px(8.)).child(Badge::outline(r.id.clone())).child(title(tr("判据", "Decision rule"))))
                .child(r.rule.clone()).child(muted(r.scope.clone()));
            for j in r.judgments.iter().filter(|j| j.state == State::Active) {
                body = body.child(row().items_start().child(Badge::new(j.kind.label())).child(muted(j.id.clone())).child(div().flex_1().child(j.text.clone())));
            }
            if o.pending.is_empty() || lead.is_none() {
                body = body.child(row().child(Self::trace(&r.id, o.pending.len(), cx))
                    .child(Self::annotate("round-note", r.id.clone(), cx)));
            }
        } else if o.pending.is_empty() {
            body = body.child(heading(tr("尚无轮次", "No rounds yet"))).child(muted(tr("Home 未返回判断。可先在本课题整理笔记。", "Home returned no judgments. You can keep notes for this case.")));
        }
        if !o.memory.is_empty() {
            body = body.child(design::Separator::new().mt(px(10.)))
                .child(row().child(Button::ghost("memory").label(tr("短记忆", "Memory"))
                    .icon(if self.memory { "chevron-down" } else { "chevron-right" })
                    .on_click(cx.listener(|w, _, _, cx| { w.memory = !w.memory; cx.notify(); })))
                    .child(muted(tr("仅作接续线索，以轮次依据为准", "For context only. Verify against the evidence."))));
            if self.memory { body = body.child(div().text_color(color::muted_foreground()).child(o.memory.clone())); }
        }
        body
    }

    fn detail(&self, o: &Overview, r: &Round, cx: &mut Context<Self>) -> Div {
        let mut body = column().child(row().child(Badge::primary(r.id.clone())).child(title(r.question.clone()).flex_1()))
            .child(muted(r.scope.clone())).child(r.rule.clone());
        for p in &o.pending {
            if p.id.split_once('/').is_some_and(|(rid, _)| rid == r.id) || p.id == r.id { body = body.child(warning(p.reason.clone())); }
        }
        for (i, j) in r.judgments.iter().enumerate().rev() {
            let id = format!("{}/{}", r.id, j.id);
            let mut section = column().gap(px(7.)).child(design::Separator::new())
                .child(row().child(status(j)).child(muted(format!("{}  ·  {}", id, j.kind.label()))).child(div().flex_1())
                    .child(Self::annotate(("j-note", i), j.anchor(&id), cx)))
                .child(div().text_color(if j.state == State::Replaced { color::muted_foreground() } else { color::foreground() }).child(j.text.clone()));
            for (n, pin) in j.refs.iter().enumerate() {
                let run = o.run(pin);
                let mut line = row().flex_wrap().child(muted(role(j.roles.get(n)))).child(pin.clone());
                if let Some(run) = run {
                    line = line.child(muted(run.code.clone()));
                    if !run.current { line = line.child(Badge::outline(tr("旧版", "Superseded"))); }
                } else { line = line.child(muted(tr("未找到该版次", "Version unavailable"))); }
                if let Some((rid, _)) = pin.split_once('/') && rid != r.id && o.round(rid).is_some() {
                    let rid = rid.to_owned();
                    line = line.child(Button::ghost(SharedString::from(format!("ref-{i}-{n}"))).label(tr("回查轮次", "See round")).icon_end("arrow-right")
                        .on_click(cx.listener(move |w, _, _, cx| { w.round = Some(rid.clone()); w.show(Page::Rounds, cx); })));
                }
                section = section.child(line);
            }
            body = body.child(section);
        }
        body = body.child(design::Separator::new()).child(title(tr("回传与更正历史", "Run revisions")));
        if r.runs.is_empty() { body = body.child(muted(tr("本轮暂无回传", "No runs for this round"))); }
        for v in r.runs.iter().rev() {
            body = body.child(row().child(if v.current { Badge::new(tr("当前版", "Current")) } else { Badge::outline(tr("旧版", "Superseded")) })
                .child(format!("{}/{}", r.id, v.pin)).child(muted(v.code.clone())));
        }
        body.child(row().child(Self::annotate("round-reflection", format!("{} · {}", r.id, tr("轮末复盘", "Round reflection")), cx)
            .label(tr("记复盘", "Write reflection"))))
    }

    pub(super) fn rounds(&self, o: &Overview, cx: &mut Context<Self>) -> Div {
        let mut body = column().child(row().child(heading(tr("轮次与依据", "Evidence"))).child(div().flex_1())
            .when(self.round.is_some(), |d| d.child(Button::ghost("all-rounds").icon("list").label(tr("全部轮次", "All rounds"))
                .on_click(cx.listener(|w, _, _, cx| { w.round = None; w.show(Page::Rounds, cx); })))));
        if let Some(r) = self.round.as_deref().and_then(|rid| o.round(rid)) { return body.child(self.detail(o, r, cx)) }
        if o.rounds.is_empty() { body = body.child(muted(tr("尚无轮次", "No rounds yet"))); }
        for (i, r) in o.rounds.iter().enumerate() {
            body = body.child(design::Separator::new())
                .child(row().child(Badge::outline(r.id.clone())).child(div().flex_1().child(r.question.clone())).child(Self::trace(&r.id, i, cx)))
                .child(muted(r.scope.clone()));
        }
        body
    }

    pub(super) fn jobs(&self, o: &Overview, cx: &mut Context<Self>) -> Div {
        let mut body = column().child(heading(tr("任务与产物", "Jobs & files")))
            .child(title(tr("Kite 本地回执", "Kite receipts")));
        match &self.kite {
            Some(Ok(r)) => {
                body = body.child(muted(format!("{}  ·  {}", r.repo, tr("仅上次回执，不代表实时队列", "Last local receipt, not a live queue"))));
                if r.jobs.is_empty() { body = body.child(tr("暂无任务回执", "No job receipts")); }
                for j in &r.jobs {
                    body = body.child(row().child(Badge::outline(j.round.clone())).child(j.name.clone()).child(div().flex_1()).child(Badge::new(j.state.clone())));
                }
                if !r.artifacts.is_empty() { body = body.child(title(tr("计算端产物", "Compute artifacts"))); }
                for a in &r.artifacts {
                    let mut line = row().flex_wrap().child(muted(format!("{}/{}", a.round, a.job))).child(a.name.clone()).child(Badge::new(a.state.clone()));
                    if a.until.is_null() && a.state == "remote" {
                        line = line.child(muted(tr("留存期未知", "Retention unknown")));
                    } else if !a.until.is_null() {
                        let until = a.until.as_str().map(str::to_owned).unwrap_or_else(|| a.until.to_string());
                        line = line.child(muted(format!("{} {until}", tr("保留至", "Until"))));
                    }
                    body = body.child(line);
                }
            }
            Some(Err(e)) => body = body.child(warning(*e)),
            None => body = body.child(muted(self.kite_status(self.source.as_ref().unwrap()))),
        }
        body = body.child(design::Separator::new()).child(title(tr("Home 留存文件", "Files retained in Home")))
            .child(muted(tr("仅列出课题内获准的相对路径。不会打开网页或运行文件。", "Approved paths within this case only. Files and webpages do not run.")));
        if o.artifacts.is_empty() { body = body.child(muted(tr("没有留存文件", "No retained files"))); }
        for (i, a) in o.artifacts.iter().enumerate() {
            let label = match a.kind { Asset::Report => tr("报告", "Report"), Asset::Artifact => tr("产物", "File") };
            body = body.child(row().child(Badge::outline(label)).child(div().flex_1().min_w_0().child(a.path.clone()))
                .child(Self::annotate(("asset-note", i), a.path.clone(), cx)));
        }
        body
    }
}

impl Kind {
    fn label(&self) -> &'static str { match self { Self::Decision => tr("决定", "Decision"), Self::Suggestion => tr("建议", "Suggestion") } }
}

impl Judgment {
    fn anchor(&self, id: &str) -> String {
        std::iter::once(id).chain(self.refs.iter().map(String::as_str)).collect::<Vec<_>>().join(" · ")
    }
}
