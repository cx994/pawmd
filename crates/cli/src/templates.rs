//! `paw templates` and `paw template list|insert|save|delete`: reusable note
//! templates backed by `fdl_core::templates` and `Core::insert_template_blocks`.

use fdl_core::editor::core::DropPlace;
use fdl_core::model::{BlockId, BlockKind};
use fdl_core::templates::{
    CustomTemplate, MAX_CUSTOM_TEMPLATES, ResolvedTemplate, TemplateError, builtin_templates,
    expand_template_vars, load_custom_templates, new_template_id, resolve_template,
    validate_template_body, validate_template_name,
};
use serde_json::{Value, json};

use crate::blocks;
use crate::fail::{R, fail};
use crate::session::{Pending, Session, arg, flag, need};

fn map_tpl_err(err: TemplateError) -> crate::fail::Fail {
    match err {
        TemplateError::Conflict => fail("conflict", err.message(false)),
        TemplateError::CorruptStorage(_) | TemplateError::Io(_) => fail("io", err.message(false)),
        other => fail("bad_args", other.message(false)),
    }
}

impl Session {
    pub(crate) fn custom_templates_for(&self, top: &str) -> R<Vec<CustomTemplate>> {
        if let Some((_, next)) = self.pending_templates.get(top) {
            return Ok(next.clone());
        }
        load_custom_templates(&self.top_dir(top)).map_err(map_tpl_err)
    }

    pub(crate) fn templates_list(&mut self, a: &Value) -> R<Value> {
        let (top, _) = self.landing(arg(a, "folder"))?;
        let custom = self.custom_templates_for(&top)?;
        let builtin: Vec<Value> = builtin_templates()
            .iter()
            .map(|b| {
                json!({
                    "id": b.id,
                    "name_zh": b.name_zh,
                    "name_en": b.name_en,
                    "desc_zh": b.desc_zh,
                    "desc_en": b.desc_en,
                    "icon": b.icon,
                    "builtin": true,
                })
            })
            .collect();
        let custom_json: Vec<Value> = custom
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "name": c.name,
                    "body": c.body,
                    "updated": c.updated,
                    "builtin": false,
                })
            })
            .collect();
        Ok(json!({
            "folder": self.full_path(&top, ""),
            "builtin": builtin,
            "custom": custom_json,
        }))
    }

    pub(crate) fn template_insert(&mut self, a: &Value) -> R<Value> {
        let i = self.doc_arg(a)?;
        let tpl_query = need(a, "template")?;
        let top = self.docs[i].top.clone();
        let custom = self.custom_templates_for(&top)?;
        let resolved = resolve_template(tpl_query, &custom).ok_or_else(|| {
            fail("not_found", format!("no template {tpl_query:?}"))
                .hint("run `paw templates` to list built-in and custom templates")
        })?;

        let zh = match arg(a, "lang") {
            Some("en") => false,
            Some("zh") => true,
            Some(other) => return Err(fail("bad_args", format!("--lang {other:?}: use zh or en"))),
            None => match &resolved {
                ResolvedTemplate::Builtin(b) => !tpl_query.trim().eq_ignore_ascii_case(b.name_en),
                ResolvedTemplate::Custom(_) => true,
            },
        };

        let now_secs = match arg(a, "date") {
            Some(raw) => fdl_core::time::parse_date(raw)
                .ok_or_else(|| fail("bad_args", format!("date {raw:?}: expected YYYY-MM-DD")))?,
            None => fdl_core::time::now(),
        };

        let expanded = expand_template_vars(resolved.body(zh), now_secs);
        let mut new = blocks::from_markdown(&expanded);
        if new.is_empty() {
            return Err(fail("bad_args", "the template holds no blocks"));
        }
        let markdown = self.docs[i].kind == "md";
        self.link(&mut new, markdown, &top)?;

        let has_explicit_place = ["after", "before", "into", "end_of", "to", "at"]
            .iter()
            .any(|k| arg(a, k).is_some());

        let ids: Vec<BlockId> = if has_explicit_place {
            let mut place_arg = a.clone();
            if arg(&place_arg, "after").is_none()
                && arg(&place_arg, "before").is_none()
                && arg(&place_arg, "into").is_none()
                && arg(&place_arg, "end_of").is_none()
                && arg(&place_arg, "to").is_none()
                && let Some(at) = arg(a, "at")
                && let Some(obj) = place_arg.as_object_mut()
            {
                obj.insert("after".into(), json!(at));
            }
            let (target, place) = self.place(i, &place_arg)?;
            let ids: Vec<BlockId> = new.iter().map(|b| b.id).collect();
            let blank = {
                let d = &self.docs[i].doc;
                d.blocks.len() == 1
                    && d.blocks[0].kind == BlockKind::Text
                    && d.blocks[0].text.is_empty()
                    && d.blocks[0].children.is_empty()
            };
            self.edit(i, |core| {
                let t = target.unwrap_or(core.doc.blocks[0].id);
                if blank {
                    let old = core.doc.blocks[0].id;
                    core.insert_blocks_at(new, t, DropPlace::Before);
                    core.delete_block(old);
                } else {
                    core.insert_blocks_at(new, t, place);
                }
                Ok(())
            })?;
            ids
        } else {
            self.edit(i, |core| {
                if let Some(last) = core.doc.blocks.last().map(|b| b.id) {
                    core.caret_to_end_of(last);
                }
                Ok(core.insert_template_blocks(new))
            })?
        };

        Ok(json!({
            "path": self.docs[i].path,
            "template": resolved.id(),
            "name": resolved.name(zh),
            "inserted": self.refs(i, &ids),
        }))
    }

    pub(crate) fn template_save(&mut self, a: &Value) -> R<Value> {
        let raw_name = need(a, "name")?;
        let (top, _) = self.landing(arg(a, "folder"))?;
        let md_arg = arg(a, "md");
        let from_arg = arg(a, "from");
        if md_arg.is_some() && from_arg.is_some() {
            return Err(fail("usage", "pass either --md or --from, not both"));
        }
        let raw_body = match (md_arg, from_arg) {
            (Some(md), None) => md.to_string(),
            (None, Some(from)) => {
                let mut r_arg = json!({ "doc": from, "split": true, "as": "md" });
                if flag(a, "section") {
                    r_arg["section"] = json!(true);
                }
                let read = self.call("read", &r_arg)?;
                read.get("text").and_then(Value::as_str).unwrap_or("").to_string()
            }
            (None, None) => {
                return Err(fail("usage", "template save needs --md TEXT|- or --from DOC[#REF]")
                    .hint("paw template save \"周报\" --md \"## 周报 ({{date}})\""));
            }
            (Some(_), Some(_)) => unreachable!(),
        };

        // Validate name and body (including credential leak guard) before mutating any state.
        let name = validate_template_name(raw_name).map_err(map_tpl_err)?;
        let body = validate_template_body(&raw_body).map_err(map_tpl_err)?;

        let base = if let Some((orig, cur)) = self.pending_templates.get(&top) {
            (orig.clone(), cur.clone())
        } else {
            let loaded = load_custom_templates(&self.top_dir(&top)).map_err(map_tpl_err)?;
            (loaded.clone(), loaded)
        };
        let (expected_before, mut next) = base;

        let now = fdl_core::time::now();
        let lower = name.to_lowercase();
        let existing_idx = next.iter().position(|t| t.name.to_lowercase() == lower || t.id == name);
        let (id, replaced) = if let Some(idx) = existing_idx {
            if !flag(a, "replace") {
                return Err(fail("exists", format!("a custom template named {name:?} already exists"))
                    .hint("pass --replace to overwrite it"));
            }
            let id = next[idx].id.clone();
            next[idx].name = name.clone();
            next[idx].body = body;
            next[idx].updated = now;
            (id, true)
        } else {
            if next.len() >= MAX_CUSTOM_TEMPLATES {
                return Err(map_tpl_err(TemplateError::TooManyTemplates(next.len() + 1)));
            }
            let id = new_template_id();
            next.push(CustomTemplate { id: id.clone(), name: name.clone(), body, updated: now });
            (id, false)
        };

        self.pending_templates.insert(top.clone(), (expected_before, next));
        self.pending.push(Pending::Templates {
            top: top.clone(),
            action: if replaced { "updated template" } else { "saved template" },
            name: name.clone(),
        });

        Ok(json!({
            "id": id,
            "name": name,
            "replaced": replaced,
            "folder": self.full_path(&top, ""),
        }))
    }

    pub(crate) fn template_delete(&mut self, a: &Value) -> R<Value> {
        let query = need(a, "template")?.trim();
        let (top, _) = self.landing(arg(a, "folder"))?;
        let base = if let Some((orig, cur)) = self.pending_templates.get(&top) {
            (orig.clone(), cur.clone())
        } else {
            let loaded = load_custom_templates(&self.top_dir(&top)).map_err(map_tpl_err)?;
            (loaded.clone(), loaded)
        };
        let (expected_before, mut next) = base;
        let ql = query.to_lowercase();
        let pos = next
            .iter()
            .position(|t| t.id == query)
            .or_else(|| next.iter().position(|t| t.name.to_lowercase() == ql));

        let Some(idx) = pos else {
            let is_builtin = builtin_templates().iter().any(|b| {
                b.id == query
                    || b.name_zh.to_lowercase() == ql
                    || b.name_en.to_lowercase() == ql
            });
            if is_builtin {
                return Err(fail("bad_args", "built-in templates cannot be deleted"));
            }
            return Err(fail("not_found", format!("no custom template {query:?}")));
        };

        let removed = next.remove(idx);
        self.pending_templates.insert(top.clone(), (expected_before, next));
        self.pending.push(Pending::Templates {
            top: top.clone(),
            action: "deleted template",
            name: removed.name.clone(),
        });

        Ok(json!({
            "id": removed.id,
            "name": removed.name,
            "folder": self.full_path(&top, ""),
        }))
    }
}
