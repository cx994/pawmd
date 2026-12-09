//! Tags are derived from text; neither storage format has a tag node.
use std::{collections::BTreeMap, ops::Range, sync::LazyLock};
use unicode_normalization::UnicodeNormalization;
use crate::model::RichText;

const MAX: usize = 64;
pub const HASHES: [char; 2] = ['#', '＃'];

fn unicode_match(re: &regex::Regex, c: char) -> bool { re.is_match(c.encode_utf8(&mut [0; 4])) }

pub fn leading(prev: Option<char>) -> bool {
    static CJK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[\p{Ideographic}\p{Hiragana}\p{Katakana}\p{Hangul}]").unwrap());
    prev.is_none_or(|c| c.is_whitespace() || "([{\"'".contains(c)
        || !c.is_ascii() && !"＃／＼＆＠＝＿－".contains(c) && (punctuation(c) || unicode_match(&CJK, c)))
}

fn segment(c: char) -> bool {
    static MARK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\p{M}").unwrap());
    c.is_alphanumeric() || matches!(c, '_' | '-') || !c.is_ascii() && unicode_match(&MARK, c)
}

fn punctuation(c: char) -> bool {
    static PUNCT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\p{P}").unwrap());
    unicode_match(&PUNCT, c)
}

fn trailing(c: char) -> bool {
    static BOUNDARY: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[\p{P}\p{S}\p{Cf}]").unwrap());
    c.is_whitespace() || c.is_ascii_punctuation() || !c.is_ascii() && unicode_match(&BOUNDARY, c)
}

/// What may still become a tag while typing (including a trailing slash).
pub fn query_valid(query: &str) -> bool {
    query.chars().count() <= MAX && !query.contains("//") && query.chars().all(|c| segment(c) || c == '/')
}

pub fn valid(body: &str) -> bool {
    query_valid(body) && body == body.trim_matches(['/', '-'])
        && body.split('/').any(|s| s.chars().any(|c| !c.is_numeric() && c != '-'))
        && !(matches!(body.len(), 3 | 4 | 6 | 8) && body.bytes().all(|b| b.is_ascii_hexdigit())
            && (body.bytes().any(|b| b.is_ascii_digit()) || body.bytes().all(|b| b.eq_ignore_ascii_case(&body.as_bytes()[0]))))
}

pub fn key(raw: &str) -> String {
    raw.trim_start_matches(HASHES).nfc().flat_map(char::to_lowercase).nfc().collect()
}

pub fn ancestors(key: &str) -> impl Iterator<Item = &str> {
    key.match_indices('/').map(|(i, _)| &key[..i])
}

/// A parent filter includes all descendants, but never a partial segment.
pub fn matches(tag: &str, filter: &str) -> bool {
    tag == filter || tag.strip_prefix(filter).is_some_and(|tail| tail.starts_with('/'))
}

/// The range includes the hash and excludes trailing decoration. Slash/hyphen
/// padding immediately after the hash stays inside the contiguous byte range.
pub fn scan(t: &RichText) -> Vec<Range<usize>> {
    let mut spans = t.spans().filter(|(_, m)| m.code || m.link.is_some() || m.inline.is_some()).peekable();
    ranges(&t.text).filter(|r| {
        while spans.peek().is_some_and(|(s, _)| s.end <= r.start) { spans.next(); }
        spans.peek().is_none_or(|(s, _)| s.start >= r.end)
    }).collect()
}

fn ranges(text: &str) -> impl Iterator<Item = Range<usize>> {
    text.match_indices(HASHES).filter_map(move |(start, hash)| {
        if !leading(text[..start].chars().next_back()) { return None }
        let tail = &text[start + hash.len()..];
        let mut end = tail.len();
        for (i, c) in tail.char_indices() {
            if tail[i..].starts_with("//") || !segment(c) && c != '/' {
                if !trailing(c) { return None }
                end = i;
                break
            }
        }
        let surface = tail[..end].trim_end_matches(['/', '-']);
        let body = surface.trim_start_matches(['/', '-']);
        valid(body).then_some(start..start + hash.len() + surface.len())
    })
}

/// Read quoted or bare values, flow lists and block lists. Unknown YAML
/// constructs are left alone; this never serializes the front matter.
pub fn front_matter_tags(front: &str) -> Vec<String> {
    let mut out = vec![];
    let mut list = false;
    for line in front.lines() {
        let clean = line.trim();
        if matches!(clean, "" | "---") || clean.starts_with('#') { continue }
        let (value, item) = if list && let Some(v) = clean.strip_prefix("- ") {
            (v.trim(), true)
        } else if !line.starts_with(char::is_whitespace) && let Some((field, v)) = clean.split_once(':') {
            let field = field.trim().trim_matches(['\'', '"']);
            list = false;
            if !(field.eq_ignore_ascii_case("tag") || field.eq_ignore_ascii_case("tags")) { continue }
            let v = v.trim();
            list = v.is_empty() || v.starts_with('#');
            if list { continue }
            (v, false)
        } else {
            list = false;
            continue
        };
        let mut quote = None;
        let mut end = value.len();
        for (i, c) in value.char_indices() {
            if quote == Some(c) { quote = None; }
            else if quote.is_none() && matches!(c, '\'' | '"') { quote = Some(c); }
            else if quote.is_none() && c == '#' && (i == 0 || value[..i].ends_with(char::is_whitespace)) { end = i; break }
        }
        let mut add = |s: &str| {
            let body = s.trim().trim_matches(['"', '\'']).trim_start_matches(HASHES).trim_matches(['/', '-']);
            if valid(body) { out.push(body.to_owned()); }
        };
        if item { add(&value[..end]); }
        else { value[..end].split(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | ',')).for_each(add); }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DocTag {
    pub key: String,
    pub shown: String,
    pub count: usize,
    /// A short excerpt from the first occurrence, absent for property tags.
    pub excerpt: Option<String>,
}

#[derive(Default)]
pub(crate) struct Collector(BTreeMap<(String, bool), DocTag>);

impl Collector {
    pub(crate) fn add(&mut self, shown: &str, excerpt: Option<&str>) {
        self.0.entry((shown.into(), excerpt.is_none())).and_modify(|t| t.count += 1).or_insert_with(|| DocTag {
            key: key(shown), shown: shown.into(), count: 1, excerpt: excerpt.map(str::to_owned),
        });
    }

    pub(crate) fn block(&mut self, t: &RichText) {
        for r in scan(t) {
            let shown = t.text[r.clone()].trim_start_matches(HASHES).trim_matches(['/', '-']);
            let context = |c: &char| !matches!(c, '\n' | '\r');
            let before = t.text[..r.start].chars().rev().take(55).take_while(context).map(char::len_utf8).sum::<usize>();
            let after = t.text[r.end..].chars().take(90).take_while(context).map(char::len_utf8).sum::<usize>();
            let (start, end) = (r.start - before, r.end + after);
            let excerpt = t.text[start..end].replace('\u{fffc}', "").split_whitespace().collect::<Vec<_>>().join(" ");
            self.add(shown, Some(&excerpt));
        }
    }

    pub(crate) fn finish(self) -> Vec<DocTag> { self.0.into_values().collect() }
}

/// Split search text into complete hashtag words and the remaining keywords.
pub fn split_query(query: &str) -> (String, Vec<String>) {
    let mut words = vec![];
    let mut tags = vec![];
    for word in query.split_whitespace() {
        if let Some(tag) = word.strip_prefix(HASHES).filter(|s| valid(s)) { tags.push(key(tag)); }
        else { words.push(word); }
    }
    (if tags.is_empty() { query.to_owned() } else { words.join(" ") }, tags)
}

#[derive(Default)]
pub struct TagStat {
    pub shown: String,
    pub docs: std::collections::BTreeSet<String>,
    pub children: Vec<String>,
    pub modified: u64,
}

/// Aggregate by canonical key, counting each document once per ancestor.
/// Parent spellings are also counted in descendant occurrences.
pub fn catalog<'a>(entries: impl IntoIterator<Item = &'a crate::store::Entry>) -> BTreeMap<String, TagStat> {
    let mut nodes = BTreeMap::<String, TagStat>::new();
    let mut spellings = BTreeMap::<String, BTreeMap<&str, usize>>::new();
    for entry in entries {
        for tag in &entry.tags {
            for (k, shown) in ancestors(&tag.key).chain([tag.key.as_str()]).zip(ancestors(&tag.shown).chain([tag.shown.as_str()])) {
                let node = nodes.entry(k.into()).or_default();
                node.docs.insert(entry.id.clone());
                node.modified = node.modified.max(entry.meta.modified);
                *spellings.entry(k.into()).or_default().entry(shown).or_default() += tag.count;
            }
        }
    }
    for (k, forms) in spellings {
        nodes.get_mut(&k).unwrap().shown = forms.into_iter().max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0))).unwrap().0.into();
        if let Some((parent, _)) = k.rsplit_once('/') { nodes.get_mut(parent).unwrap().children.push(k); }
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    fn found(text: &str) -> Vec<String> {
        scan(&RichText::plain(text)).into_iter().map(|r| text[r].into()).collect()
    }

    #[test]
    fn boundaries_and_disambiguation() {
        for (input, want) in [
            ("#tag #a/b/c #项目", vec!["#tag", "#a/b/c", "#项目"]),
            ("今天#工作，明天＃休息。日#休 仕事#予定 한#일", vec!["#工作", "＃休息", "#休", "#予定", "#일"]),
            ("(#a) [#b] {#c} '#d' “#e”", vec!["#a", "#b", "#c", "#d", "#e"]),
            ("# 标题 ## ###tag #######", vec![]),
            (r"C# F# C#lang &#123; &#x27; \#raw https://a.com/#anchor x#tag x_#a x-#b :#a .#a @#a =#a", vec![]),
            ("#ff00aa #FFF #000 #cafe #facade #bad #123 #2026 #１２３", vec!["#cafe", "#facade", "#bad"]),
            ("#a-/ #/x #q//b #foo—#bar #多 词#", vec!["#a", "#/x", "#q", "#foo", "#bar", "#多"]),
            ("#hello\u{fffc} #world", vec!["#hello", "#world"]),
            ("#工作🔥 #阶段1→阶段2 #预算¥100 #完成✅ #隐形\u{200b}分隔", vec!["#工作", "#阶段1", "#预算", "#完成", "#隐形"]),
        ] {
            assert_eq!(found(input), want, "{input}");
        }
        assert_eq!(found(&format!("#{}", "字".repeat(64))).len(), 1);
        assert!(found(&format!("#{}", "字".repeat(65))).is_empty());
        assert_eq!(key("#CAFÉ"), key("cafe\u{301}"));
        assert_eq!(ancestors("a/b/c").collect::<Vec<_>>(), ["a", "a/b"]);
    }

    #[test]
    fn markdown_model_excludes_code_links_and_formula_but_not_heading_text() {
        let doc = crate::markdown::parse_file(
            "# 计划 #q4\n\n# 标题 ##\n\n~~#styled~~ **#bold** `#inline` [#linked](https://a.com/#anchor) <https://a.com/#auto> [[页#标题]] $\\tag{#math}$ \\#escaped\n\n```txt\n#fenced\n```\n",
            "#filename", None);
        assert_eq!(doc.tags().into_iter().map(|t| t.key).collect::<Vec<_>>(), ["bold", "escaped", "q4", "styled"]);
    }

    #[test]
    fn property_forms() {
        for front in [
            "---\ntags:\n  - a\n  - 'b/c' # comment\n---\n",
            "---\ntag:\n- a\n- \"b/c\"\n---\n",
            "---\ntags: [a, b/c]\nother:\n  tags: [hidden]\n---\n",
            "---\ntag: \"a, #b/c\"\n---\n",
            "---\ntags: a b/c # note\n---\n",
            "---\nTaGs:\n  - /a/- # comment\n  - \"＃-/b/c/-\"\n  - not a tag\n  - 'not a tag either'\n---\n",
            "---\n'TAG': [/a/, -b/c-]\n---\n",
        ] { assert_eq!(front_matter_tags(front), ["a", "b/c"], "{front}"); }
    }

    #[test]
    fn excerpt_strips_objects_and_collapses_whitespace() {
        let mut tags = Collector::default();
        tags.block(&RichText::plain("before  \u{fffc}\t #work\u{fffc}  after"));
        assert_eq!(tags.finish()[0].excerpt.as_deref(), Some("before #work after"));
    }
}
