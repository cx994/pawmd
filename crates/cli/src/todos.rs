//! First-class todo & reminder operations for the CLI, `paw run` and `paw mcp`.

use std::collections::HashSet;

use fdl_core::model::{InlineReminder, RepeatRule, TodoReminderItem};
use fdl_core::tasks::{self, DAY_MS};
use serde_json::{Value, json};

use crate::blocks;
use crate::fail::{R, fail};
use crate::session::{Session, arg, flag, need, num};

fn reminder_json(r: &InlineReminder) -> Value {
    let mut v = json!({
        "expire": r.expire,
        "notify": r.notify,
        "whole_day": r.whole_day,
        "should_notify": r.should_notify,
        "markdown": r.to_markdown(),
    });
    if let Some(rep) = r.repeat {
        v["repeat"] = json!(rep.format_token());
    }
    v
}

fn item_json(doc_path: &str, it: &TodoReminderItem) -> Value {
    let mut v = json!({
        "doc": doc_path,
        "doc_id": it.doc_id,
        "doc_title": it.doc_title,
        "ref": it.block_ref,
        "text": it.text,
        "is_todo": it.is_todo,
        "done": it.done,
        "depth": it.context.depth,
    });
    if let Some(pref) = &it.context.parent_ref {
        v["parent_ref"] = json!(pref);
    }
    if !it.context.own_tags.is_empty() {
        v["tags"] = json!(it.context.own_tags);
    }
    if !it.context.effective_tags.is_empty() {
        v["effective_tags"] = json!(it.context.effective_tags);
    }
    if let Some(rem) = &it.reminder {
        v["reminder"] = reminder_json(rem);
    }
    v
}

fn build_reminder(due: &str, before: Option<&str>, repeat: Option<&str>, silent: bool) -> R<InlineReminder> {
    let now_ms = fdl_core::time::now_ms() as i64;
    let (expire, whole_day) = tasks::parse_datetime_input(due, now_ms)
        .ok_or_else(|| fail("bad_args", format!("invalid time {due:?}")).hint("use YYYY-MM-DD, YYYY-MM-DD HH:mm, HH:mm, 明天 9:00, or +30m"))?;
    let before_ms = match before {
        Some(s) => Some(tasks::parse_duration_ms(s).ok_or_else(|| fail("bad_args", format!("invalid duration {s:?}")).hint("use e.g. 0m, 5m, 15m, 1h, 1d"))?),
        None => None,
    };
    let rep = match repeat {
        Some(s) if !s.trim().is_empty() && !matches!(s.trim().to_ascii_lowercase().as_str(), "none" | "off") => {
            Some(RepeatRule::parse(s).ok_or_else(|| fail("bad_args", format!("invalid repeat rule {s:?}")).hint("use 1d, 1w, 1m, weekday, or Nd (e.g. 3d)"))?)
        }
        _ => None,
    };
    let mut rem = tasks::make_reminder(expire, whole_day, before_ms, rep);
    if silent {
        rem.should_notify = false;
    }
    Ok(rem)
}

impl Session {
    pub(crate) fn todos(&mut self, a: &Value) -> R<Value> {
        let status = arg(a, "status").unwrap_or("pending");
        if !matches!(status, "pending" | "done" | "overdue" | "today" | "upcoming" | "all") {
            return Err(fail("bad_args", format!("status {status:?}: use pending, done, overdue, today, upcoming, or all")));
        }
        let with_reminder = flag(a, "with_reminder");
        let untagged = flag(a, "untagged");
        let tree = flag(a, "tree");
        let category = if untagged {
            Some(tasks::TaskCategory::Untagged)
        } else {
            arg(a, "category").map(tasks::TaskCategory::from_raw)
        };
        let limit = num(a, "limit");
        let filter_doc_id = match arg(a, "doc") {
            Some(spec) => {
                let i = self.doc_arg(&json!({ "doc": spec }))?;
                Some((self.docs[i].id.clone(), self.docs[i].path.clone()))
            }
            None => None,
        };

        let mut items: Vec<(String, TodoReminderItem)> = Vec::new();
        let mut live_ids: HashSet<String> = HashSet::new();
        for d in &self.docs {
            if d.kind == "board" || d.kind == "table" { continue; }
            if let Some(id) = &d.id {
                live_ids.insert(id.clone());
            }
            let doc_id = d.id.clone().unwrap_or_else(|| d.key.clone());
            for t in d.doc.tasks_and_reminders() {
                items.push((d.path.clone(), t.to_item(d.top.clone(), doc_id.clone(), d.title.clone())));
            }
        }
        for e in &self.entries {
            if e.meta.folder.is_some() || live_ids.contains(&e.id) { continue; }
            let doc_path = self.label(e);
            for it in e.todo_items() {
                items.push((doc_path.clone(), it));
            }
        }

        if let Some((ref fid, ref fpath)) = filter_doc_id {
            items.retain(|(p, it)| fid.as_deref() == Some(it.doc_id.as_str()) || p == fpath);
        }
        if with_reminder {
            items.retain(|(_, it)| it.reminder.is_some());
        }

        let now_ms = fdl_core::time::now_ms() as i64;
        if tree {
            let doc_paths: std::collections::HashMap<String, String> = items.iter()
                .map(|(p, it)| (it.doc_id.clone(), p.clone()))
                .collect();
            let flat: Vec<TodoReminderItem> = items.into_iter().map(|(_, it)| it).collect();
            let forest = tasks::build_forest(&flat);
            let st = match status {
                "all" => tasks::TaskStatus::All,
                "done" => tasks::TaskStatus::Done,
                "pending" => tasks::TaskStatus::Pending,
                "overdue" => tasks::TaskStatus::Overdue,
                "today" => tasks::TaskStatus::Today,
                "upcoming" => tasks::TaskStatus::Upcoming,
                _ => tasks::TaskStatus::Pending,
            };
            let (mut rows, matched_total) = tasks::project_tasks(
                &forest,
                &tasks::TaskQuery {
                    category: category.as_ref(),
                    status: st,
                    now_ms,
                    include_overdue_today: false,
                    todos_only: category.is_some(),
                },
                &HashSet::new(),
            );
            if let Some(n) = limit {
                rows.truncate(n);
            }
            let json_rows: Vec<Value> = rows.into_iter().map(|r| {
                let node = &forest.nodes[r.node];
                let path = doc_paths.get(&node.key.doc_id).cloned().unwrap_or_default();
                let mut v = json!({
                    "doc": path,
                    "doc_id": node.key.doc_id,
                    "doc_title": node.doc_title,
                    "ref": node.key.block_ref,
                    "text": node.text,
                    "is_todo": node.is_todo,
                    "done": node.done,
                    "depth": r.depth,
                    "context_only": r.context_only,
                    "done_children": r.done_children,
                    "total_children": r.total_children,
                });
                if let Some(p) = node.parent {
                    v["parent_ref"] = json!(forest.nodes[p].key.block_ref);
                }
                if !node.own_tags.is_empty() { v["tags"] = json!(node.own_tags); }
                if !node.effective_tags.is_empty() { v["effective_tags"] = json!(node.effective_tags); }
                if let Some(rem) = &node.earliest_reminder { v["reminder"] = reminder_json(rem); }
                v
            }).collect();
            return Ok(json!({
                "status": status,
                "tree": true,
                "total": matched_total,
                "items": json_rows,
            }));
        }

        if let Some(ref cat) = category {
            items.retain(|(_, it)| it.is_todo && cat.matches_tags(&it.context.effective_tags));
        }

        let today = tasks::local_day(now_ms);
        let tomorrow_start = tasks::local_day_start(now_ms) + DAY_MS;
        items.retain(|(_, it)| match status {
            "all" => true,
            "done" => it.is_todo && it.done,
            "pending" => !it.done,
            "overdue" => !it.done && it.reminder.is_some_and(|r| r.expire < now_ms),
            "today" => !it.done && it.reminder.is_some_and(|r| tasks::local_day(r.expire) == today),
            "upcoming" => !it.done && it.reminder.is_some_and(|r| r.expire >= tomorrow_start),
            _ => true,
        });

        items.sort_by(|(pa, a), (pb, b)| {
            (a.done, a.reminder.map_or(i64::MAX, |r| r.expire), pa.as_str(), tasks::block_ref_order(&a.block_ref))
                .cmp(&(b.done, b.reminder.map_or(i64::MAX, |r| r.expire), pb.as_str(), tasks::block_ref_order(&b.block_ref)))
        });

        let total = items.len();
        if let Some(n) = limit {
            items.truncate(n);
        }
        Ok(json!({
            "status": status,
            "total": total,
            "items": items.iter().map(|(p, it)| item_json(p, it)).collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn todo_add(&mut self, a: &Value) -> R<Value> {
        let i = self.doc_arg(a)?;
        if matches!(self.docs[i].kind, "board" | "table") {
            return Err(fail("bad_kind", format!("{} is a {}: add todos to a document", self.docs[i].path, self.docs[i].kind)));
        }
        let mut text = need(a, "text")?.trim().to_string();
        if text.is_empty() {
            return Err(fail("bad_args", "todo text cannot be empty"));
        }
        if let Some(cat_raw) = arg(a, "category") {
            let cat = tasks::TaskCategory::from_raw(cat_raw);
            text = tasks::ensure_category_tag(&text, &cat);
        }
        let reminder = match arg(a, "due") {
            Some(due) => Some(build_reminder(due, arg(a, "notify_before").or(arg(a, "before")), arg(a, "repeat"), flag(a, "silent"))?),
            None => None,
        };
        let parent_pin = match arg(a, "parent") {
            Some(at) => {
                let bid = blocks::resolve(&self.docs[i].doc, at)?;
                Some(blocks::pin_of(&self.docs[i].doc, bid).ok_or_else(|| fail("bad_ref", format!("no block {at}")))?)
            }
            None => None,
        };
        let block_ref = if let Some(ref pin) = parent_pin {
            let p = pin.clone();
            let t = text.clone();
            self.edit(i, move |core| tasks::append_subtask(&mut core.doc, &p, &t, reminder).map_err(|e| fail("bad_kind", e.to_string())))?
        } else {
            self.edit(i, |core| Ok(tasks::append_todo(&mut core.doc, &text, reminder)))?
        };
        let mut out = json!({
            "path": self.docs[i].path,
            "ref": block_ref,
            "text": text,
            "done": false,
        });
        if let Some(pin) = parent_pin {
            out["parent_ref"] = json!(pin);
        }
        if let Some(r) = &reminder {
            out["reminder"] = reminder_json(r);
        }
        Ok(out)
    }

    pub(crate) fn todo_done(&mut self, a: &Value) -> R<Value> {
        let i = self.doc_arg(a)?;
        if matches!(self.docs[i].kind, "board" | "table") {
            return Err(fail("bad_kind", format!("{} is a {}: cannot toggle todo", self.docs[i].path, self.docs[i].kind)));
        }
        let at = need(a, "at")?;
        let bid = blocks::resolve(&self.docs[i].doc, at)?;
        let pin = blocks::pin_of(&self.docs[i].doc, bid).ok_or_else(|| fail("bad_ref", format!("no block {at}")))?;
        let done = a.get("done").and_then(Value::as_bool).unwrap_or(true);
        let res = self.edit(i, |core| tasks::set_todo_done(&mut core.doc, &pin, done).map_err(|e| fail("bad_kind", e.to_string())))?;
        let mut out = json!({
            "path": self.docs[i].path,
            "ref": res.new_ref,
            "done": res.done,
            "advanced": res.advanced_reminder.is_some(),
        });
        if let Some(r) = &res.advanced_reminder {
            out["next_reminder"] = reminder_json(r);
        }
        Ok(out)
    }

    pub(crate) fn remind_set(&mut self, a: &Value) -> R<Value> {
        let i = self.doc_arg(a)?;
        if matches!(self.docs[i].kind, "board" | "table") {
            return Err(fail("bad_kind", format!("{} is a {}: reminders belong in documents", self.docs[i].path, self.docs[i].kind)));
        }
        let at = need(a, "at")?;
        let bid = blocks::resolve(&self.docs[i].doc, at)?;
        let pin = blocks::pin_of(&self.docs[i].doc, bid).ok_or_else(|| fail("bad_ref", format!("no block {at}")))?;
        let clear = flag(a, "clear") || arg(a, "time").is_some_and(|t| matches!(t.trim().to_ascii_lowercase().as_str(), "none" | "clear" | "off"));
        let reminder = if clear {
            None
        } else {
            let due = arg(a, "time").or(arg(a, "due")).ok_or_else(|| fail("bad_args", "remind set needs --at/--time TIME or --clear"))?;
            Some(build_reminder(due, arg(a, "before").or(arg(a, "notify_before")), arg(a, "repeat"), flag(a, "silent"))?)
        };
        let new_ref = self.edit(i, |core| tasks::set_block_reminder(&mut core.doc, &pin, reminder).map_err(|e| fail("bad_kind", e.to_string())))?;
        let mut out = json!({
            "path": self.docs[i].path,
            "ref": new_ref,
            "cleared": reminder.is_none(),
        });
        if let Some(r) = &reminder {
            out["reminder"] = reminder_json(r);
        }
        Ok(out)
    }

    pub(crate) fn remind_snooze(&mut self, a: &Value) -> R<Value> {
        let i = self.doc_arg(a)?;
        if matches!(self.docs[i].kind, "board" | "table") {
            return Err(fail("bad_kind", format!("{} is a {}: reminders belong in documents", self.docs[i].path, self.docs[i].kind)));
        }
        let at = need(a, "at")?;
        let bid = blocks::resolve(&self.docs[i].doc, at)?;
        let pin = blocks::pin_of(&self.docs[i].doc, bid).ok_or_else(|| fail("bad_ref", format!("no block {at}")))?;
        let now_ms = fdl_core::time::now_ms() as i64;
        let target_ms = if let Some(u) = arg(a, "until") {
            tasks::parse_datetime_input(u, now_ms)
                .map(|(ms, _)| ms)
                .ok_or_else(|| fail("bad_args", format!("invalid --until time {u:?}")))?
        } else if let Some(d) = arg(a, "for") {
            let delta = tasks::parse_duration_ms(d)
                .ok_or_else(|| fail("bad_args", format!("invalid --for duration {d:?}")).hint("use e.g. 15m, 1h, 1d"))?;
            now_ms + delta
        } else {
            return Err(fail("bad_args", "remind snooze needs --for DURATION (e.g. 15m) or --until TIME"));
        };
        let (new_ref, rem) = self.edit(i, |core| tasks::snooze_block_reminder(&mut core.doc, &pin, target_ms).map_err(|e| fail("bad_kind", e.to_string())))?;
        Ok(json!({
            "path": self.docs[i].path,
            "ref": new_ref,
            "until": target_ms,
            "reminder": reminder_json(&rem),
        }))
    }
}
