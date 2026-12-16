use super::*;
use crate::{editor::view::{Editor, EditorEvent}, model::{Block, Document, RichText}, store::{Entry, Store}};
use fdl_core::tasks;
use std::time::Duration;

pub(super) struct Desk {
    store: Store,
    entries: Vec<Entry>,
}

impl Desk {
    fn open(c: &Connection) -> anyhow::Result<Self> {
        let path = paths::open_desk(&c.home, &c.case)?;
        let mut desk = Self { store: Store::open_isolated(path)?, entries: Vec::new() };
        desk.list();
        Ok(desk)
    }

    fn list(&mut self) {
        self.entries = self.store.list().into_iter().filter(|e| e.meta.markdown && e.meta.folder.is_none() && !e.meta.local()).collect();
        self.entries.sort_by_key(|e| std::cmp::Reverse(e.meta.modified));
    }

    fn guard(&self, id: &str) -> anyhow::Result<()> {
        paths::check_tree(self.store.top_dir())?;
        anyhow::ensure!(self.entries.iter().any(|e| e.id == id), "unknown note");
        let file = self.store.file_path(id).ok_or_else(|| anyhow::anyhow!("missing"))?;
        anyhow::ensure!(paths::checked(&file, false)?.starts_with(self.store.top_dir()), "outside desk");
        Ok(())
    }

    fn create(&mut self, doc: &Document) -> anyhow::Result<String> {
        paths::check_tree(self.store.top_dir())?;
        let id = self.store.create_markdown(doc, "")?;
        self.list();
        Ok(id)
    }

    fn toggle(&mut self, id: &str, pin: &str, done: bool) -> anyhow::Result<()> {
        self.guard(id)?;
        tasks::store_set_todo_done(&mut self.store, id, pin, done)?;
        self.list();
        Ok(())
    }

    fn add(&mut self, text: &str) -> anyhow::Result<()> {
        let title = tr("个人待办", "Personal tasks");
        if let Some(e) = self.entries.iter().find(|e| e.meta.parent.is_none() && e.title == title) {
            self.guard(&e.id)?;
            tasks::store_append_todo(&mut self.store, &e.id, text, None)?;
            self.list();
        } else {
            let mut doc = Document { title: RichText::plain(title), ..Default::default() };
            tasks::append_todo(&mut doc, text, None);
            self.create(&doc)?;
        }
        Ok(())
    }
}

pub(super) struct Editing {
    id: String, pub editor: Entity<Editor>, dirty: bool, save: Option<Task<()>>, _sub: Subscription,
}

impl Research {
    pub(super) fn annotate(id: impl Into<ElementId>, anchor: String, cx: &mut Context<Self>) -> Button {
        Button::ghost(id).icon("pen-line").label(tr("写批注", "Annotate"))
            .on_click(cx.listener(move |w, _, _, cx| {
                w.show(Page::Notes, cx);
                w.anchor = Some(anchor.clone());
                w.filter.update(cx, |f, cx| f.set_text("", cx));
            }))
    }

    fn enable(&mut self, cx: &mut Context<Self>) {
        if self.data().is_none() { return }
        let Some(source) = &self.source else { return };
        match Desk::open(source) {
            Ok(desk) => {
                Store::set_active_dir(desk.store.top_dir());
                self.desk = Some(desk);
                self.notice = None;
            }
            Err(_) => self.notice = Some(paths::unsafe_desk()),
        }
        cx.notify();
    }

    pub(super) fn flush(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(n) = &mut self.note else { return true };
        if !n.dirty { return true }
        let Some(desk) = &mut self.desk else { return false };
        let doc = &n.editor.read(cx).core.doc;
        if desk.guard(&n.id).and_then(|_| desk.store.save(&n.id, doc)).is_err() {
            self.notice = Some(tr("未保存，检查磁盘变化或权限。", "Not saved. Check permissions or external edits."));
            cx.notify();
            return false
        }
        n.dirty = false;
        self.notice = None;
        cx.notify();
        true
    }

    pub(super) fn leave_note(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.flush(cx) { return false }
        if let Some(n) = self.note.take() && let Some(d) = self.desk.as_mut() {
            if paths::check_tree(d.store.top_dir()).is_ok() {
                d.store.forget_loaded(&n.id);
                d.list();
            } else {
                self.desk = None;
            }
        }
        true
    }

    fn edit(&mut self, id: &str, annotation: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(desk) = &self.desk else { return };
        let Ok(mut doc) = desk.guard(id).and_then(|_| desk.store.load_for_edit(id, false)) else {
            self.notice = Some(tr("无法安全打开该笔记，请重新载入。", "Could not safely open this note. Reload the desk."));
            cx.notify();
            return
        };
        let Some(e) = desk.entries.iter().find(|e| e.id == id) else { return };
        // A trailing empty paragraph is lost in a Markdown round trip. Restore
        // the typing position below the reference when creating an annotation.
        if annotation { doc.blocks.push(Block::text("")); }
        let editor = cx.new(|cx| {
            let mut ed = Editor::new(doc, e.meta.modified, e.meta.width, window, cx);
            ed.markdown = true;
            ed.core.markdown = true;
            ed.created = e.meta.created;
            if annotation && let Some(last) = ed.core.doc.blocks.last() { ed.core.caret_to_end_of(last.id); }
            ed
        });
        let sub = cx.subscribe(&editor, |w, editor, event, cx| {
            let Some(n) = &mut w.note else { return };
            if n.editor != editor { return }
            match event {
                EditorEvent::Changed => {
                    n.dirty = true;
                    n.save = Some(cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_millis(500)).await;
                        let _ = weak.update(cx, |w, cx| w.flush(cx));
                    }));
                    cx.notify();
                }
                EditorEvent::Save => { w.flush(cx); }
                // No file, tag, or global library navigation from a desk.
                _ => {}
            }
        });
        window.focus(&editor.read(cx).focus.clone(), cx);
        self.note = Some(Editing { id: id.into(), editor, dirty: false, save: None, _sub: sub });
        self.notice = None;
        cx.notify();
    }

    fn new_note(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(desk) = &mut self.desk else { return };
        let mut doc = Document { title: RichText::plain(label), ..Default::default() };
        if let Some(anchor) = &self.anchor && let Some(c) = &self.source {
            doc.blocks = vec![Block::text(&format!("{} · {anchor}", c.case))];
        }
        match desk.create(&doc) {
            Ok(id) => {
                let anchored = self.anchor.take().is_some();
                self.filter.update(cx, |f, cx| f.set_text("", cx));
                self.edit(&id, anchored, window, cx);
            }
            Err(_) => { self.notice = Some(paths::unsafe_desk()); cx.notify(); }
        }
    }

    pub(super) fn add_todo(&mut self, cx: &mut Context<Self>) {
        let text = self.todo.read(cx).text.trim();
        if text.is_empty() || self.note.is_some() { return }
        let Some(desk) = &mut self.desk else { return };
        let text = match &self.anchor { Some(a) => format!("{text}  ·  {a}"), None => text.to_owned() };
        if desk.add(&text).is_ok() {
            self.todo.update(cx, |f, cx| f.set_text("", cx));
            self.notice = None;
        } else { self.notice = Some(paths::unsafe_desk()); }
        cx.notify();
    }

    pub(super) fn note_header(&self, note: &Editing, cx: &mut Context<Self>) -> Div {
        row().flex_none().px(px(18.)).py(px(12.)).flex_wrap()
            .child(Button::ghost("back").icon("arrow-left").label(tr("笔记与待办", "Notes & tasks"))
                .on_click(cx.listener(|w, _, _, cx| w.show(Page::Notes, cx))))
            .child(div().flex_1())
            .when_some(self.notice, |d, msg| d.child(muted(msg).text_color(color::warning_foreground()))
                .child(Button::outline("copy").label(tr("另存副本", "Save a copy")).on_click(cx.listener(|w, _, _, cx| {
                    if let (Some(desk), Some(n)) = (&mut w.desk, &mut w.note)
                        && desk.create(&n.editor.read(cx).core.doc).is_ok() {
                        n.dirty = false;
                        w.show(Page::Notes, cx);
                    }
                }))))
            .child(Button::ghost("save").label(if note.dirty { tr("保存", "Save") } else { tr("已保存", "Saved") })
                .disabled(!note.dirty).on_click(cx.listener(|w, _, _, cx| { w.flush(cx); })))
    }

    pub(super) fn notes(&self, cx: &mut Context<Self>) -> Div {
        let mut body = column().child(heading(tr("笔记与待办", "Notes & tasks")));
        if let Some(Err(_)) = self.overview { body = body.child(warning(tr("Home 连接失败，复核状态未知。", "Home unavailable. Review status unknown."))); }
        if let Some(o) = self.data() && !o.pending.is_empty() {
            body = body.child(row().flex_wrap().child(warning(format!("{}  ·  {}", o.pending[0].id, o.pending[0].reason)).flex_1())
                .child(Button::ghost("review").label(tr("回看判断", "Review")).on_click(cx.listener(|w, _, _, cx| w.show(Page::Now, cx)))));
        }
        if let Some(a) = &self.anchor {
            body = body.child(row().child(Badge::outline(tr("引用", "Reference"))).child(div().flex_1().child(a.clone()))
                .child(Button::ghost("clear-ref").icon("x").on_click(cx.listener(|w, _, _, cx| { w.anchor = None; cx.notify(); }))));
        }
        let Some(desk) = &self.desk else {
            let case = self.source.as_ref().map_or("", |s| &s.case);
            return body.child(title(format!("desk/{case}/")))
                .child(tr("启用后会在此目录创建或打开 PawMD 笔记库。个人记录不改动 Home 判断，不进入普通库搜索或提醒。", "Enable a PawMD library here. Personal notes do not affect Home judgments, global search or reminders."))
                .child(row().child(Button::primary("enable").label(tr("启用本课题笔记", "Enable case notes")).on_click(cx.listener(|w, _, _, cx| w.enable(cx)))));
        };
        let query = self.filter.read(cx).text.trim().to_lowercase();
        let selected = desk.entries.iter().filter(|e| query.is_empty() || e.title.to_lowercase().contains(&query) || e.body.to_lowercase().contains(&query)).collect::<Vec<_>>();
        let tasks: Vec<_> = selected.iter().flat_map(|e| e.todo_items()).filter(|t| t.is_todo).collect();
        let label = if self.anchor.is_some() { tr("新建批注", "New annotation") } else { tr("新建笔记", "New note") };
        body = body.child(row().flex_wrap().child(field("search", &self.filter))
            .child(Button::outline("new-note").icon("plus").label(label).on_click(cx.listener(move |w, _, window, cx| {
                let title = w.anchor.as_deref().map(|a| format!("{} {}", tr("批注", "Note on"), a.split(" · ").next().unwrap_or(a).replace('/', "-")));
                w.new_note(title.as_deref().unwrap_or(label), window, cx);
            })))
            .child(Button::ghost("meeting").label(tr("会议记录", "Meeting notes")).on_click(cx.listener(|w, _, window, cx| w.new_note(tr("会议记录", "Meeting notes"), window, cx)))))
            .child(title(tr("个人待办", "Personal tasks")))
            .child(row().child(field("task", &self.todo)).child(Button::outline("add-task").label(tr("添加", "Add")).on_click(cx.listener(|w, _, _, cx| w.add_todo(cx)))));
        for (i, t) in tasks.into_iter().enumerate() {
            let (id, pin, done) = (t.doc_id, t.block_ref, t.done);
            let src = id.clone();
            body = body.child(row()
                .child(design::focus::focusable(div().id(("task", i)).p(px(4.)).child(design::Checkbox::new(done))
                    .on_click(cx.listener(move |w, _, _, cx| {
                        if let Some(d) = &mut w.desk {
                            w.notice = d.toggle(&id, &pin, !done).err().map(|_| tr("待办已变化或不可写。请重新载入。", "Task changed or is not writable. Reload the desk."));
                            cx.notify();
                        }
                    })), design::R))
                .child(div().flex_1().min_w_0().when(done, |d| d.text_color(color::muted_foreground()).line_through()).child(t.text))
                .child(Button::ghost(("from", i)).label(tr("原笔记", "Source")).on_click(cx.listener(move |w, _, window, cx| w.edit(&src, false, window, cx)))));
        }
        body = body.child(design::Separator::new())
            .child(row().child(title(tr("课题笔记", "Case notes"))).child(div().flex_1())
                .child(Button::ghost("relist").icon("sync-ring").label(tr("重新载入", "Reload")).on_click(cx.listener(|w, _, _, cx| {
                    if let Some(d) = &mut w.desk {
                        if paths::check_tree(d.store.top_dir()).is_ok() { d.list(); w.notice = None; }
                        else { w.desk = None; w.notice = Some(paths::unsafe_desk()); }
                        cx.notify();
                    }
                }))));
        if selected.is_empty() { body = body.child(muted(tr("没有匹配的 Markdown 笔记", "No matching Markdown notes"))); }
        for (i, e) in selected.into_iter().enumerate() {
            let id = e.id.clone();
            body = body.child(design::focus::focusable(column().id(("note", i)).gap(px(2.)).p(px(8.)).rounded(px(design::R)).hover(|s| s.bg(color::muted()))
                .child(row().child(design::icon("doc-md", 16., color::muted_foreground())).child(div().flex_1().truncate().child(e.title.clone())))
                .child(muted(e.body.lines().next().unwrap_or_default().to_string()).ml(px(26.)).truncate())
                .on_click(cx.listener(move |w, _, window, cx| w.edit(&id, false, window, cx))), design::R));
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Connection, Desk, paths};
    use std::fs;

    #[test]
    fn desk_is_case_local_and_refuses_redirects() {
        let home = std::env::temp_dir().join(format!("pawmd-case-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&home).unwrap();
        let home = fdl_core::top_folders::plain(home.canonicalize().unwrap());
        let c = Connection { home: home.clone(), case: "rank".into(), ..Default::default() };
        for invalid in ["", "../rank", "..", "-B", "D:rank", "NUL", "sky/rank", "rank.", "a\\b"] {
            assert!(paths::open_desk(&home, invalid).is_err());
        }
        assert!(!home.join("desk").exists());
        let work = home.join("work/rank");
        fs::create_dir_all(work.join("reports")).unwrap();
        let memory = work.join("memory.md");
        fs::write(&memory, "采用 B").unwrap();
        fs::write(work.join("reports/meeting.html"), "inert").unwrap();
        assert!(paths::artifact(&work, "reports/meeting.html", true).is_ok());
        for p in ["reports/../memory.md", "../rank/memory.md", "artifacts/raw", "reports/C:file", "reports/..\\memory.md"] {
            assert!(paths::artifact(&work, p, true).is_err());
        }
        {
            let mut rank = Desk::open(&c).unwrap();
            rank.add("核对 R18/J2").unwrap();
            let item = rank.entries[0].todo_items().remove(0);
            rank.toggle(&item.doc_id, &item.block_ref, true).unwrap();
            assert!(rank.entries[0].todo_items()[0].done);
            let mut sky = Desk::open(&Connection { case:"sky".into(), ..c.clone() }).unwrap();
            assert!(sky.entries.is_empty());
            assert!(sky.toggle(&item.doc_id, &item.block_ref, false).is_err());
            assert!(!home.join("work/sky").exists());
            assert!(Desk::open(&c).unwrap().entries[0].todo_items()[0].done);
            fs::hard_link(&memory, home.join("desk/rank/alias.md")).unwrap();
            assert!(rank.add("blocked").is_err());
            assert!(Desk::open(&c).is_err());
            fs::hard_link(&memory, work.join("reports/also.md")).unwrap();
            assert!(paths::artifact(&work, "reports/also.md", true).is_err());
        }
        assert_eq!(fs::read_to_string(&memory).unwrap(), "采用 B");
        fs::remove_dir_all(home).unwrap();
    }
}
