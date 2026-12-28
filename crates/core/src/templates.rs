//! Note templates, lightweight date variable expansion (`{{date}}`, `{{month}}`,
//! `{{time}}`, `{{datetime}}`), per-library custom template persistence
//! (`<library>/.pawmd/templates.json`), and secret / API-key leak interception.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const MAX_CUSTOM_TEMPLATES: usize = 40;
pub const MAX_TEMPLATE_NAME_CHARS: usize = 64;
pub const MAX_TEMPLATE_BODY_CHARS: usize = 16_000;
pub const MAX_TEMPLATE_ID_CHARS: usize = 80;
pub const TEMPLATES_FILE: &str = "templates.json";
const STORAGE_VERSION: u32 = 1;

/// Category of detected secret or credential (never carries the raw secret value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialKind {
    OpenAiLike,
    GitHubToken,
    AwsAccessKey,
    GoogleApiKey,
    ServiceToken,
    PrivateKey,
    BearerOrSecret,
}

impl CredentialKind {
    pub fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::OpenAiLike, true) => "OpenAI / Anthropic / Stripe 密钥",
            (Self::OpenAiLike, false) => "OpenAI / Anthropic / Stripe secret key",
            (Self::GitHubToken, true) => "GitHub 访问令牌",
            (Self::GitHubToken, false) => "GitHub personal access token",
            (Self::AwsAccessKey, true) => "AWS Access Key ID",
            (Self::AwsAccessKey, false) => "AWS Access Key ID",
            (Self::GoogleApiKey, true) => "Google / Gemini API 密钥",
            (Self::GoogleApiKey, false) => "Google / Gemini API key",
            (Self::ServiceToken, true) => "第三方服务令牌（Slack / HuggingFace / npm / PyPI）",
            (Self::ServiceToken, false) => "service token (Slack / HuggingFace / npm / PyPI)",
            (Self::PrivateKey, true) => "PEM 私钥",
            (Self::PrivateKey, false) => "PEM private key",
            (Self::BearerOrSecret, true) => "Bearer 令牌或显式密钥赋值",
            (Self::BearerOrSecret, false) => "Bearer token or explicit secret assignment",
        }
    }
}

impl fmt::Display for CredentialKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label(false))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateError {
    EmptyName,
    NameTooLong(usize),
    InvalidNameChars,
    EmptyBody,
    BodyTooLong(usize),
    InvalidBodyChars,
    CredentialLeak(CredentialKind),
    TooManyTemplates(usize),
    InvalidId(String),
    DuplicateId(String),
    DuplicateName(String),
    CorruptStorage(String),
    Conflict,
    EmptyResult,
    Io(String),
}

impl TemplateError {
    pub fn message(&self, zh: bool) -> String {
        match self {
            Self::EmptyName => if zh { "模板名称不能为空".into() } else { "Template name cannot be empty".into() },
            Self::NameTooLong(n) => if zh {
                format!("模板名称过长（{n} 字，最多 {MAX_TEMPLATE_NAME_CHARS} 字）")
            } else {
                format!("Template name is too long ({n} chars, max {MAX_TEMPLATE_NAME_CHARS})")
            },
            Self::InvalidNameChars => if zh { "模板名称包含非法控制字符".into() } else { "Template name contains disallowed control characters".into() },
            Self::EmptyBody => if zh { "模板内容不能为空".into() } else { "Template body cannot be empty".into() },
            Self::BodyTooLong(n) => if zh {
                format!("模板内容过长（{n} 字，最多 {MAX_TEMPLATE_BODY_CHARS} 字）")
            } else {
                format!("Template body is too long ({n} chars, max {MAX_TEMPLATE_BODY_CHARS})")
            },
            Self::InvalidBodyChars => if zh { "模板内容包含非法控制字符".into() } else { "Template body contains disallowed control characters".into() },
            Self::CredentialLeak(kind) => if zh {
                format!("检测到疑似敏感凭据（{}），已阻止保存到模板中。请替换为占位符后再试。", kind.label(true))
            } else {
                format!("Detected possible credential ({}); blocked from saving into a reusable template. Replace it with a placeholder first.", kind.label(false))
            },
            Self::TooManyTemplates(n) => if zh {
                format!("自定义模板数量已达上限（{n}/{MAX_CUSTOM_TEMPLATES}）")
            } else {
                format!("Custom template limit exceeded ({n}/{MAX_CUSTOM_TEMPLATES})")
            },
            Self::InvalidId(id) => if zh {
                format!("模板 ID 无效：{id:?}")
            } else {
                format!("Invalid template ID: {id:?}")
            },
            Self::DuplicateId(id) => if zh {
                format!("模板 ID 重复：{id:?}")
            } else {
                format!("Duplicate template ID: {id:?}")
            },
            Self::DuplicateName(name) => if zh {
                format!("已存在同名模板「{name}」")
            } else {
                format!("A custom template named {name:?} already exists")
            },
            Self::CorruptStorage(reason) => if zh {
                format!("自定义模板文件损坏或版本不兼容，已暂停写入以保护原数据：{reason}")
            } else {
                format!("Custom template storage is corrupt or incompatible; writes disabled to protect data: {reason}")
            },
            Self::Conflict => if zh {
                "自定义模板已在其他窗口或命令行更新，请重新打开后再试".into()
            } else {
                "Custom templates changed on disk since they were loaded; reload and retry".into()
            },
            Self::EmptyResult => if zh { "模板展开后没有可插入的内容块".into() } else { "Template produced no insertable blocks".into() },
            Self::Io(e) => if zh { format!("读写模板失败：{e}") } else { format!("Template storage I/O failed: {e}") },
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message(false))
    }
}

impl std::error::Error for TemplateError {}

// ---- Credential leak guard ----

static RE_OPENAI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bsk-(?:ant-|proj-|live-|test-)?[A-Za-z0-9_-]{20,}\b").unwrap());
static RE_GITHUB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b").unwrap());
static RE_AWS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap());
static RE_GOOGLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bAIza[0-9A-Za-z_-]{30,}\b").unwrap());
static RE_SERVICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:xox[baprs]-[0-9A-Za-z-]{16,}|hf_[A-Za-z0-9]{20,}|npm_[A-Za-z0-9]{20,}|pypi-[A-Za-z0-9_-]{30,})\b").unwrap());
static RE_PEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----").unwrap());
static RE_BEARER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bauthorization\s*:\s*bearer\s+([A-Za-z0-9._~+/=-]{20,})").unwrap());
static RE_ASSIGN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\b(?:api[_-]?key|secret[_-]?key|access[_-]?token)\s*[:=]\s*["']?([A-Za-z0-9._~+/=-]{24,})["']?"#).unwrap());

fn is_placeholder_value(val: &str) -> bool {
    let upper = val.to_ascii_uppercase();
    const MARKERS: &[&str] = &[
        "YOUR_", "EXAMPLE_", "PLACEHOLDER", "REDACTED", "CHANGE_ME", "REPLACE_ME", "INSERT_", "DUMMY_", "SAMPLE_",
    ];
    if MARKERS.iter().any(|m| upper.contains(m)) {
        return true;
    }
    let alnum: Vec<char> = val.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if alnum.is_empty() {
        return true;
    }
    let first = alnum[0].to_ascii_uppercase();
    if alnum.iter().all(|c| c.to_ascii_uppercase() == first) {
        return true;
    }
    if alnum.iter().all(|c| matches!(c.to_ascii_uppercase(), 'X' | '0')) {
        return true;
    }
    false
}

/// Scans text for API keys, tokens, private keys, and explicit secret assignments.
/// Returns only the [`CredentialKind`] category and never exposes the matched secret.
pub fn guard_credentials(text: &str) -> Result<(), CredentialKind> {
    if RE_PEM.is_match(text) {
        return Err(CredentialKind::PrivateKey);
    }
    for m in RE_OPENAI.find_iter(text) {
        let rest = m.as_str().trim_start_matches("sk-");
        if !is_placeholder_value(rest) {
            return Err(CredentialKind::OpenAiLike);
        }
    }
    for m in RE_GITHUB.find_iter(text) {
        if !is_placeholder_value(m.as_str()) {
            return Err(CredentialKind::GitHubToken);
        }
    }
    for m in RE_AWS.find_iter(text) {
        if !is_placeholder_value(m.as_str()) {
            return Err(CredentialKind::AwsAccessKey);
        }
    }
    for m in RE_GOOGLE.find_iter(text) {
        if !is_placeholder_value(m.as_str()) {
            return Err(CredentialKind::GoogleApiKey);
        }
    }
    for m in RE_SERVICE.find_iter(text) {
        if !is_placeholder_value(m.as_str()) {
            return Err(CredentialKind::ServiceToken);
        }
    }
    for caps in RE_BEARER.captures_iter(text) {
        if let Some(val) = caps.get(1)
            && !is_placeholder_value(val.as_str())
        {
            return Err(CredentialKind::BearerOrSecret);
        }
    }
    for caps in RE_ASSIGN.captures_iter(text) {
        if let Some(val) = caps.get(1)
            && !is_placeholder_value(val.as_str())
        {
            return Err(CredentialKind::BearerOrSecret);
        }
    }
    Ok(())
}

// ---- Validation ----

fn has_bad_name_char(s: &str) -> bool {
    s.chars().any(|c| (c as u32) <= 0x1f || c == '\x7f')
}

fn has_bad_body_char(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        matches!(u, 0x00..=0x08 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f)
    })
}

fn validate_name_shape(name: &str) -> Result<String, TemplateError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(TemplateError::EmptyName);
    }
    let count = trimmed.chars().count();
    if count > MAX_TEMPLATE_NAME_CHARS {
        return Err(TemplateError::NameTooLong(count));
    }
    if has_bad_name_char(trimmed) {
        return Err(TemplateError::InvalidNameChars);
    }
    Ok(trimmed.to_string())
}

pub(crate) fn validate_body_shape(body: &str) -> Result<String, TemplateError> {
    let norm = body.replace("\r\n", "\n").replace('\r', "\n");
    if norm.trim().is_empty() {
        return Err(TemplateError::EmptyBody);
    }
    let count = norm.chars().count();
    if count > MAX_TEMPLATE_BODY_CHARS {
        return Err(TemplateError::BodyTooLong(count));
    }
    if has_bad_body_char(&norm) {
        return Err(TemplateError::InvalidBodyChars);
    }
    Ok(norm)
}

pub fn validate_template_name(name: &str) -> Result<String, TemplateError> {
    let clean = validate_name_shape(name)?;
    guard_credentials(&clean).map_err(TemplateError::CredentialLeak)?;
    Ok(clean)
}

pub fn validate_template_body(body: &str) -> Result<String, TemplateError> {
    let clean = validate_body_shape(body)?;
    guard_credentials(&clean).map_err(TemplateError::CredentialLeak)?;
    Ok(clean)
}

fn validate_id(id: &str) -> Result<String, TemplateError> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TEMPLATE_ID_CHARS || has_bad_name_char(trimmed) {
        return Err(TemplateError::InvalidId(id.to_string()));
    }
    Ok(trimmed.to_string())
}

// ---- Placeholder expansion ----

fn fence_marker(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let n = trimmed.bytes().take_while(|&b| b == first).count();
    if n < 3 {
        return None;
    }
    Some((first, n, trimmed[n..].trim()))
}

fn expand_line_outside_inline_code(line: &str, vars: &[(&str, &str)]) -> String {
    if !line.contains("{{") {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 16);
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            let ticks = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            i += ticks;
            // Find matching closing backtick run of the same length.
            let mut found = None;
            let mut j = i;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                    if run == ticks {
                        found = Some(j + run);
                        break;
                    }
                    j += run;
                } else {
                    j += 1;
                }
            }
            if let Some(end) = found {
                out.push_str(&line[start..end]);
                i = end;
            } else {
                out.push_str(&line[start..i]);
            }
            continue;
        }
        if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            let rest = &line[i..];
            if let Some((pat, val)) = vars.iter().find(|(p, _)| rest.starts_with(*p)) {
                out.push_str(val);
                i += pat.len();
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Expands lightweight date/time variables (`{{date}}`, `{{month}}`, `{{time}}`, `{{datetime}}`)
/// while preserving fenced code blocks, inline code spans, and any unknown `{{...}}` tokens.
pub fn expand_template_vars(body: &str, now_secs: u64) -> String {
    let norm = body.replace("\r\n", "\n").replace('\r', "\n");
    if !norm.contains("{{") {
        return norm;
    }
    let (y, m, d, h, mi) = crate::time::civil(now_secs);
    let date = format!("{y:04}-{m:02}-{d:02}");
    let month = format!("{y:04}-{m:02}");
    let time = format!("{h:02}:{mi:02}");
    let datetime = format!("{date} {time}");
    let vars = [
        ("{{date}}", date.as_str()),
        ("{{month}}", month.as_str()),
        ("{{time}}", time.as_str()),
        ("{{datetime}}", datetime.as_str()),
    ];

    let mut out = String::with_capacity(norm.len() + 32);
    let mut in_fence: Option<(u8, usize)> = None;
    for (idx, line) in norm.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if let Some((ch, n)) = in_fence {
            out.push_str(line);
            if let Some((c2, n2, rest)) = fence_marker(line)
                && c2 == ch
                && n2 >= n
                && rest.is_empty()
            {
                in_fence = None;
            }
            continue;
        }
        if let Some((ch, n, _)) = fence_marker(line) {
            in_fence = Some((ch, n));
            out.push_str(line);
            continue;
        }
        out.push_str(&expand_line_outside_inline_code(line, &vars));
    }
    out
}

// ---- Built-in templates ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinTemplate {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub name_en: &'static str,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
    pub icon: &'static str,
    pub body_zh: &'static str,
    pub body_en: &'static str,
}

impl BuiltinTemplate {
    pub fn name(self, zh: bool) -> &'static str { if zh { self.name_zh } else { self.name_en } }
    pub fn desc(self, zh: bool) -> &'static str { if zh { self.desc_zh } else { self.desc_en } }
    pub fn body(self, zh: bool) -> &'static str { if zh { self.body_zh } else { self.body_en } }
}

pub const BUILTIN_TEMPLATES: &[BuiltinTemplate] = &[
    BuiltinTemplate {
        id: "builtin-paper",
        name_zh: "文献阅读",
        name_en: "Paper Reading",
        desc_zh: "题录元信息、核心结论、方法设计与局限性",
        desc_en: "Metadata, thesis, method design, evidence & follow-ups",
        icon: "file-text",
        body_zh: "## 文献阅读（{{date}}）\n\n- **题目**：\n- **作者**：\n- **来源与年份**：\n- **链接**：\n- **阅读日期**：{{date}}\n\n### 核心问题与结论\n\n-\n\n### 方法与关键设计\n\n-\n\n### 实验与证据\n\n-\n\n### 局限性与后续想法\n\n- [ ] 复现或验证关键结论",
        body_en: "## Paper Reading ({{date}})\n\n- **Title**:\n- **Authors**:\n- **Venue & Year**:\n- **Link**:\n- **Date Read**: {{date}}\n\n### Core Problem & Conclusion\n\n-\n\n### Method & Key Design\n\n-\n\n### Experiments & Evidence\n\n-\n\n### Limitations & Follow-up Ideas\n\n- [ ] Verify or reproduce key findings",
    },
    BuiltinTemplate {
        id: "builtin-experiment",
        name_zh: "实验记录",
        name_en: "Experiment Log",
        desc_zh: "假设目标、参数配置表、观测结果与下一步",
        desc_en: "Hypothesis, config table, observations & next actions",
        icon: "code",
        body_zh: "## 实验记录（{{date}}）\n\n### 假设与目标\n\n-\n\n### 环境与参数配置\n\n| 参数 | 取值 | 备注 |\n| --- | --- | --- |\n| 模型 / 版本 | | |\n| 数据集 | | |\n| 关键超参 | | |\n\n### 结果与观测\n\n-\n\n### 结论与下一步\n\n- [ ] 记录对比指标并决定下一轮改动",
        body_en: "## Experiment Log ({{date}})\n\n### Hypothesis & Goal\n\n-\n\n### Environment & Parameters\n\n| Parameter | Value | Notes |\n| --- | --- | --- |\n| Model / Version | | |\n| Dataset | | |\n| Key Hyperparams | | |\n\n### Results & Observations\n\n-\n\n### Conclusion & Next Steps\n\n- [ ] Record comparison metrics and plan the next iteration",
    },
    BuiltinTemplate {
        id: "builtin-meeting",
        name_zh: "组会纪要",
        name_en: "Meeting Notes",
        desc_zh: "参会议题、讨论要点、决议与待办行动项",
        desc_en: "Attendees, agenda, discussion points, decisions & action items",
        icon: "ft-person",
        body_zh: "## 组会纪要（{{date}}）\n\n- **时间**：{{datetime}}\n- **参会人**：\n- **议题**：\n\n### 讨论要点\n\n-\n\n### 决议事项\n\n-\n\n### 行动项\n\n- [ ] 明确负责人与截止日期",
        body_en: "## Meeting Notes ({{date}})\n\n- **Time**: {{datetime}}\n- **Attendees**:\n- **Agenda**:\n\n### Discussion Points\n\n-\n\n### Decisions\n\n-\n\n### Action Items\n\n- [ ] Assign owner and due date",
    },
    BuiltinTemplate {
        id: "builtin-retro",
        name_zh: "项目复盘",
        name_en: "Project Retro",
        desc_zh: "目标结果对比与 Keep / Problem / Try 复盘",
        desc_en: "Goal vs outcome comparison with Keep / Problem / Try",
        icon: "list-todo",
        body_zh: "## 项目复盘（{{date}}）\n\n### 目标与结果对比\n\n- **原定目标**：\n- **实际结果**：\n\n### Keep（做得好的）\n\n-\n\n### Problem（遇到的问题）\n\n-\n\n### Try（改进措施）\n\n- [ ] 落实下一阶段流程或方案改进",
        body_en: "## Project Retro ({{date}})\n\n### Goal vs Outcome\n\n- **Planned Goal**:\n- **Actual Outcome**:\n\n### Keep (What Worked Well)\n\n-\n\n### Problem (What Went Wrong)\n\n-\n\n### Try (Improvements)\n\n- [ ] Apply process or design improvements next cycle",
    },
];

pub fn builtin_templates() -> &'static [BuiltinTemplate] {
    BUILTIN_TEMPLATES
}

// ---- Custom template persistence ----

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTemplate {
    pub id: String,
    pub name: String,
    pub body: String,
    #[serde(default)]
    pub updated: u64,
}

#[derive(Serialize, Deserialize)]
struct TemplateFile {
    version: u32,
    templates: Vec<CustomTemplate>,
}

pub fn templates_path(library_root: &Path) -> PathBuf {
    library_root.join(crate::store::INTERNAL).join(TEMPLATES_FILE)
}

pub fn new_template_id() -> String {
    format!("tpl-{}", uuid::Uuid::new_v4().simple())
}

fn validate_loaded_rows(rows: &[CustomTemplate]) -> Result<Vec<CustomTemplate>, TemplateError> {
    if rows.len() > MAX_CUSTOM_TEMPLATES {
        return Err(TemplateError::CorruptStorage(format!("too many templates: {} > {MAX_CUSTOM_TEMPLATES}", rows.len())));
    }
    let mut ids = HashSet::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id = validate_id(&row.id).map_err(|e| TemplateError::CorruptStorage(e.to_string()))?;
        if !ids.insert(id.clone()) {
            return Err(TemplateError::CorruptStorage(format!("duplicate id {id:?}")));
        }
        let name = validate_name_shape(&row.name).map_err(|e| TemplateError::CorruptStorage(e.to_string()))?;
        let body = validate_body_shape(&row.body).map_err(|e| TemplateError::CorruptStorage(e.to_string()))?;
        out.push(CustomTemplate { id, name, body, updated: row.updated });
    }
    Ok(out)
}

/// Loads custom templates from `<library_root>/.pawmd/templates.json`.
/// Missing file returns `Ok(vec![])`; malformed or invalid data fails closed with `CorruptStorage`.
pub fn load_custom_templates(library_root: &Path) -> Result<Vec<CustomTemplate>, TemplateError> {
    let path = templates_path(library_root);
    let raw = match crate::vfs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(TemplateError::CorruptStorage(e.to_string())),
    };
    let parsed: TemplateFile = serde_json::from_str(&raw)
        .map_err(|e| TemplateError::CorruptStorage(format!("invalid JSON: {e}")))?;
    if parsed.version != STORAGE_VERSION {
        return Err(TemplateError::CorruptStorage(format!("unsupported version {}", parsed.version)));
    }
    validate_loaded_rows(&parsed.templates)
}

fn rename_with_retry(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    for wait in [5, 10, 20, 40, 80, 160, 320, 400] {
        match crate::vfs::rename(tmp, dst) {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => std::thread::sleep(std::time::Duration::from_millis(wait)),
            r => return r,
        }
    }
    crate::vfs::rename(tmp, dst)
}

/// Atomically persists custom templates with optimistic concurrency check against `expected_before`
/// and credential-leak scanning on every added or modified entry.
pub fn save_custom_templates(
    library_root: &Path,
    expected_before: &[CustomTemplate],
    next: &[CustomTemplate],
) -> Result<Vec<CustomTemplate>, TemplateError> {
    let on_disk = load_custom_templates(library_root)?;
    if on_disk != expected_before {
        return Err(TemplateError::Conflict);
    }
    if next.len() > MAX_CUSTOM_TEMPLATES {
        return Err(TemplateError::TooManyTemplates(next.len()));
    }
    let prev_by_id: HashMap<&str, &CustomTemplate> = expected_before.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut normalized = Vec::with_capacity(next.len());
    for row in next {
        let id = validate_id(&row.id)?;
        if !ids.insert(id.clone()) {
            return Err(TemplateError::DuplicateId(id));
        }
        let unchanged = prev_by_id
            .get(id.as_str())
            .is_some_and(|old| old.name == row.name.trim() && old.body == row.body.replace("\r\n", "\n").replace('\r', "\n"));
        let (name, body) = if unchanged {
            (validate_name_shape(&row.name)?, validate_body_shape(&row.body)?)
        } else {
            (validate_template_name(&row.name)?, validate_template_body(&row.body)?)
        };
        let key = name.to_lowercase();
        if !names.insert(key) {
            return Err(TemplateError::DuplicateName(name));
        }
        normalized.push(CustomTemplate { id, name, body, updated: row.updated });
    }

    let path = templates_path(library_root);
    if let Some(dir) = path.parent() {
        crate::vfs::create_dir_all(dir).map_err(|e| TemplateError::Io(e.to_string()))?;
    }
    let payload = TemplateFile { version: STORAGE_VERSION, templates: normalized.clone() };
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| TemplateError::Io(e.to_string()))?;
    let tmp = path.with_file_name(format!("{TEMPLATES_FILE}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = crate::vfs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        rename_with_retry(&tmp, &path)
    })();
    if let Err(e) = write_res {
        let _ = crate::vfs::remove_file(&tmp);
        return Err(TemplateError::Io(e.to_string()));
    }
    Ok(normalized)
}

/// Resolution result for looking up a template by ID or name (custom overrides built-in).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedTemplate {
    Custom(CustomTemplate),
    Builtin(BuiltinTemplate),
}

impl ResolvedTemplate {
    pub fn id(&self) -> &str {
        match self {
            Self::Custom(c) => &c.id,
            Self::Builtin(b) => b.id,
        }
    }

    pub fn name(&self, zh: bool) -> &str {
        match self {
            Self::Custom(c) => &c.name,
            Self::Builtin(b) => b.name(zh),
        }
    }

    pub fn body(&self, zh: bool) -> &str {
        match self {
            Self::Custom(c) => &c.body,
            Self::Builtin(b) => b.body(zh),
        }
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self, Self::Builtin(_))
    }
}

/// Resolves a template by exact ID first, then case-insensitive name (custom first, then built-in zh/en).
pub fn resolve_template(query: &str, custom: &[CustomTemplate]) -> Option<ResolvedTemplate> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(c) = custom.iter().find(|t| t.id == q) {
        return Some(ResolvedTemplate::Custom(c.clone()));
    }
    if let Some(b) = BUILTIN_TEMPLATES.iter().find(|t| t.id == q) {
        return Some(ResolvedTemplate::Builtin(*b));
    }
    let ql = q.to_lowercase();
    if let Some(c) = custom.iter().find(|t| t.name.to_lowercase() == ql) {
        return Some(ResolvedTemplate::Custom(c.clone()));
    }
    if let Some(b) = BUILTIN_TEMPLATES.iter().find(|t| t.name_zh.to_lowercase() == ql || t.name_en.to_lowercase() == ql) {
        return Some(ResolvedTemplate::Builtin(*b));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Core, Pos, Selection, TITLE};
    use crate::model::{Block, Document, RichText};

    fn tmp_dir(tag: &str) -> PathBuf {
        let p = crate::vfs::temp_dir().join(format!("pawmd-tpl-{tag}-{}", uuid::Uuid::new_v4().simple()));
        crate::vfs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn guard_credentials_catches_secrets_and_allows_normal_markdown() {
        // Construct fake test tokens dynamically so secret scanners are not triggered on literals.
        let openai = format!("sk-{}", "aB3dE5fG7h".repeat(3));
        let anthropic = format!("sk-ant-{}", "xY9zW8vU7t".repeat(3));
        let proj = format!("sk-proj-{}", "aB3dE5".repeat(5));
        let ghp = format!("ghp_{}", "9a8B7c6D5e".repeat(3));
        let aws = format!("AKIA{}", "7G8H9J2K3L4M5N6P");
        let google = format!("AIza{}", "SyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6");
        let slack = format!("xoxb-{}", "1234567890-abcdef123456");
        let pem = format!("-----BEGIN RSA {}-----\nabc\n-----END RSA {}-----", "PRIVATE KEY", "PRIVATE KEY");
        let bearer = format!("Authorization: Bearer {}", "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc");
        let assign = format!("api_key = \"{}\"", "k9Lm2Np4Qr6St8Uv0Wx2Yz4Ab6");

        assert_eq!(guard_credentials(&openai), Err(CredentialKind::OpenAiLike));
        assert_eq!(guard_credentials(&anthropic), Err(CredentialKind::OpenAiLike));
        assert_eq!(guard_credentials(&proj), Err(CredentialKind::OpenAiLike));
        assert_eq!(guard_credentials(&ghp), Err(CredentialKind::GitHubToken));
        assert_eq!(guard_credentials(&aws), Err(CredentialKind::AwsAccessKey));
        assert_eq!(guard_credentials(&google), Err(CredentialKind::GoogleApiKey));
        assert_eq!(guard_credentials(&slack), Err(CredentialKind::ServiceToken));
        assert_eq!(guard_credentials(&pem), Err(CredentialKind::PrivateKey));
        assert_eq!(guard_credentials(&bearer), Err(CredentialKind::BearerOrSecret));
        assert_eq!(guard_credentials(&assign), Err(CredentialKind::BearerOrSecret));

        // Ensure error messages never echo the raw secret.
        let err = validate_template_body(&format!("Key: {openai}")).unwrap_err();
        assert!(!err.message(true).contains(&openai));
        assert!(!err.message(false).contains(&openai));

        // Normal academic/engineering content, DOIs, commit SHAs, and obvious placeholders must pass.
        let safe = [
            "## Paper Notes ({{date}})\n- DOI: 10.1145/3613904.3642596\n- Commit: 9f75e3adc86ec6ab24d212090b94cba2f9b55781",
            "api_key = \"YOUR_API_KEY_HERE_XXXXXXXXXX\"",
            "Authorization: Bearer EXAMPLE_TOKEN_PLACEHOLDER_12345",
            "secret_key: XXXXXXXXXXXXXXXXXXXXXXXXXXXX",
            "https://arxiv.org/abs/2401.12345",
        ];
        for s in safe {
            assert_eq!(guard_credentials(s), Ok(()), "false positive on: {s}");
        }
        // All built-in templates must pass validation.
        for b in builtin_templates() {
            assert!(validate_template_name(b.name_zh).is_ok());
            assert!(validate_template_name(b.name_en).is_ok());
            assert!(validate_template_body(b.body_zh).is_ok());
            assert!(validate_template_body(b.body_en).is_ok());
        }
    }

    #[test]
    fn expand_vars_preserves_code_and_unknown_placeholders() {
        let ts = crate::time::local_to_unix(2026, 12, 28, 9, 5) as u64;
        let input = "Date: {{date}} Month: {{month}} Time: {{time}} Full: {{datetime}}\nKeep: {{author}} `{{date}}`\n```md\n{{date}}\n```\nAfter {{date}}";
        let out = expand_template_vars(input, ts);
        assert_eq!(
            out,
            "Date: 2026-12-28 Month: 2026-12 Time: 09:05 Full: 2026-12-28 09:05\nKeep: {{author}} `{{date}}`\n```md\n{{date}}\n```\nAfter 2026-12-28"
        );
    }

    #[test]
    fn custom_storage_roundtrip_caps_conflict_and_fail_closed() {
        let dir = tmp_dir("storage");
        assert_eq!(load_custom_templates(&dir).unwrap(), vec![]);

        let t1 = CustomTemplate { id: "tpl-1".into(), name: "Daily".into(), body: "## {{date}}\n- [ ] Check".into(), updated: 100 };
        let saved = save_custom_templates(&dir, &[], std::slice::from_ref(&t1)).unwrap();
        assert_eq!(saved, vec![t1.clone()]);
        assert_eq!(load_custom_templates(&dir).unwrap(), vec![t1.clone()]);

        // Optimistic concurrency conflict if expected_before is stale.
        let t2 = CustomTemplate { id: "tpl-2".into(), name: "Weekly".into(), body: "## Weekly".into(), updated: 200 };
        assert_eq!(save_custom_templates(&dir, &[], &[t1.clone(), t2.clone()]), Err(TemplateError::Conflict));

        // 16,000-char body cap.
        let huge = "a".repeat(MAX_TEMPLATE_BODY_CHARS + 1);
        assert!(matches!(validate_template_body(&huge), Err(TemplateError::BodyTooLong(_))));
        assert!(validate_template_body(&"a".repeat(MAX_TEMPLATE_BODY_CHARS)).is_ok());

        // 40-template cap.
        let too_many: Vec<CustomTemplate> = (0..=MAX_CUSTOM_TEMPLATES)
            .map(|i| CustomTemplate { id: format!("id-{i}"), name: format!("Name {i}"), body: "ok".into(), updated: i as u64 })
            .collect();
        assert!(matches!(save_custom_templates(&dir, &saved, &too_many), Err(TemplateError::TooManyTemplates(41))));

        // Corrupt storage fails closed and refuses to overwrite.
        let path = templates_path(&dir);
        let corrupt = "{ not valid json";
        std::fs::write(&path, corrupt).unwrap();
        assert!(matches!(load_custom_templates(&dir), Err(TemplateError::CorruptStorage(_))));
        assert!(matches!(save_custom_templates(&dir, &[], &[t2]), Err(TemplateError::CorruptStorage(_))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), corrupt);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn insert_template_non_destructive_and_single_undo() {
        let ts = crate::time::local_to_unix(2026, 12, 28, 14, 30) as u64;
        let md = "## Notes ({{date}})\n- Item {{month}}\n- [ ] Task";

        // 1. Mid-line caret splits cleanly without deleting any existing text, and 1 undo reverts all.
        let mut doc = Document::default();
        doc.title = RichText::plain("My Note");
        let p0 = Block::text("HelloWorld");
        let p0_id = p0.id;
        doc.blocks = vec![p0];
        let mut core = Core::new(doc);
        core.sel = Selection::caret(Pos::new(p0_id, 5));
        let before = core.doc.clone();

        let ids = core.insert_template_markdown(md, ts).unwrap();
        assert_eq!(ids.len(), 3);
        assert_eq!(core.doc.blocks[0].text.plain_text(), "Hello");
        assert_eq!(core.doc.blocks[1].text.plain_text(), "Notes (2026-12-28)");
        assert_eq!(core.doc.blocks[2].text.plain_text(), "Item 2026-12");
        assert_eq!(core.doc.blocks[3].text.plain_text(), "Task");
        assert_eq!(core.doc.blocks[4].text.plain_text(), "World");

        core.undo();
        assert_eq!(core.doc, before);

        // 2. Active text selection is preserved (inserted at selection end, never deleted).
        core.sel = Selection { anchor: Pos::new(p0_id, 0), head: Pos::new(p0_id, 5) };
        let before_sel = core.doc.clone();
        core.insert_template_markdown("## Sec {{date}}\n- Body", ts).unwrap();
        assert_eq!(core.doc.blocks[0].text.plain_text(), "Hello");
        assert_eq!(core.doc.blocks[1].text.plain_text(), "Sec 2026-12-28");
        assert_eq!(core.doc.blocks[3].text.plain_text(), "World");
        core.undo();
        assert_eq!(core.doc, before_sel);

        // 3. Caret in TITLE preserves title untouched and inserts at top of body.
        core.sel = Selection::caret(Pos::new(TITLE, 2));
        core.insert_template_markdown("## Top", ts).unwrap();
        assert_eq!(core.doc.title.plain_text(), "My Note");
        assert_eq!(core.doc.blocks[0].text.plain_text(), "Top");
        assert_eq!(core.doc.blocks[1].text.plain_text(), "HelloWorld");
        core.undo();
        assert_eq!(core.doc, before_sel);

        // 4. Empty paragraph placeholder is replaced cleanly with no stray blank line.
        let mut empty_doc = Document::default();
        empty_doc.blocks = vec![Block::text("")];
        let mut core2 = Core::new(empty_doc);
        core2.sel = Selection::caret(Pos::new(core2.doc.blocks[0].id, 0));
        let before_empty = core2.doc.clone();
        core2.insert_template_markdown("## Only\n- Line", ts).unwrap();
        assert_eq!(core2.doc.blocks.len(), 2);
        assert_eq!(core2.doc.blocks[0].text.plain_text(), "Only");
        assert_eq!(core2.doc.blocks[1].text.plain_text(), "Line");
        core2.undo();
        assert_eq!(core2.doc, before_empty);
    }
}
