use super::*;
use std::fs;

pub(super) struct Form {
    fields: [Entity<TextField>; 8],
    kite: bool,
}

impl Form {
    pub fn new(window: &mut Window, cx: &mut Context<Research>) -> Self {
        let path = settings_dir().join("research.json");
        let config: Connection = paths::checked(&path, false).ok().and_then(|p| crate::store::read_bounded(&p, 32768).ok())
            .and_then(|s| serde_json::from_slice(&s).ok()).unwrap_or_default();
        let values = [config.python.display().to_string(), config.kit.display().to_string(), config.home.display().to_string(),
            config.case.clone(), config.kite.display().to_string(), config.repo.display().to_string(), config.alias.clone(), config.git.display().to_string()];
        let hints = [tr("Python 可执行文件", "Python executable"), tr("包含 home.py 的目录", "Folder containing home.py"),
            tr("包含 work 的独立档案根目录", "Separate archive containing work"), tr("课题代号", "Case ID"),
            tr("包含 kite/kite.py 的目录", "Folder containing kite/kite.py"), tr("已核对的 Git 工作目录", "Verified Git working directory"),
            tr("预期的仓库代号", "Expected repository alias"), tr("Git 可执行文件", "Git executable")];
        let fields = std::array::from_fn(|i| {
            let input = cx.new(|cx| {
                let mut f = TextField::new(hints[i], cx);
                f.set_text(&values[i], cx);
                f.tab_events = true;
                f
            });
            cx.subscribe_in(&input, window, move |w, _, ev, window, cx| {
                use crate::input::TextFieldEvent::*;
                let n = if w.form.kite { 8 } else { 4 };
                match ev {
                    Submit | Tab => window.focus(&w.form.fields[(i + 1) % n].focus_handle(cx), cx),
                    ShiftTab => window.focus(&w.form.fields[(i + n - 1) % n].focus_handle(cx), cx),
                    Changed => { w.notice = None; cx.notify(); }
                    _ => {}
                }
            }).detach();
            input
        });
        Self { fields, kite: config.with_kite() }
    }

    fn connection(&self, cx: &App) -> Connection {
        let get = |i: usize| self.fields[i].read(cx).text.trim().to_string();
        let mut source = Connection { python: get(0).into(), kit: get(1).into(), home: get(2).into(), case: get(3), ..Default::default() };
        if self.kite { source.kite = get(4).into(); source.repo = get(5).into(); source.alias = get(6); source.git = get(7).into(); }
        source
    }

    fn save(&self, cx: &App) -> anyhow::Result<()> {
        let dir = settings_dir();
        let path = dir.join("research.json");
        let source = self.connection(cx);
        let bytes = serde_json::to_vec_pretty(&source)?;
        fs::create_dir_all(&dir)?;
        paths::checked(&dir, true)?;
        let tmp = dir.join(format!("research-{}.tmp", uuid::Uuid::new_v4()));
        let mut f = fs::File::create_new(&tmp)?;
        std::io::Write::write_all(&mut f, &bytes)?;
        drop(f);
        fs::rename(tmp, path)?;
        Ok(())
    }
}

impl Research {
    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        let picked = crate::devtools::take_pick();
        let prompt = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions {
            files: matches!(i, 0 | 7), directories: !matches!(i, 0 | 7), multiple: false, prompt: Some(tr("选择", "Select").into()), extensions: None
        }));
        let epoch = self.epoch;
        cx.spawn(async move |weak, cx| {
            let paths = if let Some(p) = prompt { p.await.ok().and_then(Result::ok).flatten() } else { picked };
            if let Some(p) = paths.and_then(|v| v.into_iter().next()) {
                let _ = weak.update(cx, |w, cx| if w.epoch == epoch && w.page == Page::Setup {
                    w.form.fields[i].update(cx, |f, cx| f.set_text(&p.to_string_lossy(), cx));
                    w.notice = None;
                    cx.notify();
                });
            }
        }).detach();
    }

    pub(super) fn setup(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let labels = ["Python", tr("Home 工具根", "Home tools"), tr("独立档案", "Research Home"), tr("课题", "Case"),
            tr("Kite 工具根", "Kite tools"), tr("算法仓", "Repository"), tr("仓库代号", "Repo alias"), "Git"];
        let mut content = column().child(heading(tr("连接科研课题", "Connect a research case")))
            .child(muted(tr("仅使用你信任的本机解释器和工具目录。每次连接都需要你确认，不会自动运行。", "Only select trusted local Python and tool folders. Each connection requires your confirmation."))).child(div().h(px(4.)));
        for (i, label) in labels.into_iter().enumerate() {
            if i == 4 {
                content = content.child(row().mt(px(6.)).child(crate::settings::switch("with-kite", self.form.kite)
                    .on_click(cx.listener(|w, _, _, cx| { w.form.kite = !w.form.kite; w.notice = None; cx.notify(); })))
                    .child(tr("读取 Kite 本地回执", "Read local Kite receipts")).child(muted(tr("可选", "Optional"))));
                if !self.form.kite { break }
            }
            let input = &self.form.fields[i];
            content = content.child(row().child(div().w(px(112.)).flex_none().child(label))
                .child(design::Field::new(("setting", i)).focused(input.focus_handle(cx).is_focused(window))
                    .flex_1().min_w_0().child(div().flex_1().min_w_0().child(input.clone())))
                .when(i != 3 && i != 6, |d| d.child(Button::outline(("choose", i)).label(tr("选择", "Choose"))
                    .on_click(cx.listener(move |w, _, _, cx| w.pick(i, cx))))));
        }
        content.child(design::Separator::new().mt(px(8.)))
            .child(muted(if self.form.kite {
                tr("执行 home.py overview 和 kite.py status，只查选定课题。不会提交任务或改动档案。", "Runs home.py overview and kite.py status for this case only. No job submission or archive edits.")
            } else { tr("只执行 home.py overview。连接不会创建笔记目录或改动档案。", "Only runs home.py overview. Connecting does not create a desk or change the archive.") }))
            .child(row()
                .child(Button::primary("connect").label(tr("信任并连接", "Trust and connect")).on_click(cx.listener(|w, _, _, cx| {
                    let c = w.form.connection(cx);
                    if w.form.kite && (c.kite.as_os_str().is_empty() || c.repo.as_os_str().is_empty() || c.alias.is_empty() || c.git.as_os_str().is_empty()) {
                        w.notice = Some(tr("请补齐 Kite 设置，或关闭回执开关。", "Complete Kite settings or turn off receipts."));
                        cx.notify();
                    } else { w.refresh(c, cx); }
                })))
                .child(Button::ghost("save-settings").label(tr("在本机记住设置", "Save settings locally")).on_click(cx.listener(|w, _, _, cx| {
                    w.notice = Some(if w.form.save(cx).is_ok() { tr("已在本机保存。下次仍需确认连接。", "Saved locally. You will still need to confirm.") }
                        else { tr("无法保存连接设置。", "Could not save connection settings.") });
                    cx.notify();
                }))))
    }
}
