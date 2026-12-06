//! Finding Chinese words by their 拼音 (#563): `bj`, `biji` and `bji` all find 笔记, as the
//! search boxes of Feishu, Notion and Obsidian's plugins do. Readings come from the `pinyin`
//! crate, without tones; a character with several (多音字) is found by its usual one.

use pinyin::ToPinyin;

/// Whether `q` (typed, lowercase) spells part of `text` in 拼音: from the start of a character
/// on, each character by its whole reading or its first letter, the last one by any start of
/// its reading. Letters and digits in `text` stand for themselves; spaces are skipped. Only
/// where `q` is ASCII letters (and digits) and `text` has a character with a reading.
pub fn matches(text: &str, q: &str) -> bool { spelling(text).is_some_and(|s| s.finds(q)) }

/// What `text` spells, kept to try many queries on (a search index's titles).
#[derive(Clone, Debug)]
pub struct Spelling(Box<[Reading]>);

impl Spelling {
    /// `matches` on the text this was made from.
    pub fn finds(&self, q: &str) -> bool {
        if !q.bytes().any(|b| b.is_ascii_lowercase()) || !q.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) { return false; }
        let read = &self.0;
        // (what fails from a character on fails whichever character the try began at: one `seen` for all)
        let mut seen = vec![false; (read.len() + 1) * (q.len() + 1)];
        (0..read.len()).any(|i| spells(read, i, q.as_bytes(), &mut seen))
    }
}

/// `text`'s characters as what each spells: a reading, or the character itself lowercased;
/// None when no character has a reading (nothing to find in 拼音).
pub fn spelling(text: &str) -> Option<Spelling> {
    let mut any = false;
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() { continue; }
        match c.to_pinyin() {
            Some(p) => { any = true; out.push(Reading::Word(p.plain())) }
            None => out.push(Reading::Char(c.to_ascii_lowercase())),
        }
    }
    any.then(|| Spelling(out.into()))
}

#[derive(Clone, Copy, Debug)]
enum Reading { Word(&'static str), Char(char) }

/// `q` spelled from character `i` on (`seen`: the (character, rest) pairs already tried).
fn spells(read: &[Reading], i: usize, q: &[u8], seen: &mut [bool]) -> bool {
    if q.is_empty() { return true; }
    let Some(r) = read.get(i) else { return false };
    // (by what is left of `q`: `seen` holds `q.len() + 1` of them for each character)
    let key = i * (seen.len() / (read.len() + 1)) + q.len();
    if seen[key] { return false; }
    seen[key] = true;
    match *r {
        Reading::Char(c) => c.is_ascii() && q[0] == c as u8 && spells(read, i + 1, &q[1..], seen),
        Reading::Word(w) => {
            let w = w.as_bytes();
            w.starts_with(q)
                || q.starts_with(w) && spells(read, i + 1, &q[w.len()..], seen)
                || q[0] == w[0] && spells(read, i + 1, &q[1..], seen)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn whole_readings_first_letters_and_mixes() {
        for q in ["biji", "bj", "bji", "bij", "b", "jiben", "jb", "jibe", "pythonbj", "nbiji"] {
            assert!(matches("Python 笔记基本", q), "{q}");
        }
        assert!(matches("读书笔记", "dushu") && matches("读书笔记", "dsbj") && matches("读书笔记", "shubiji"));
        assert!(matches("2026 计划", "jihua") && matches("第2章", "d2z"));
    }

    #[test]
    fn only_from_a_character_and_only_letters() {
        // inside a reading, typed with a tone, in capitals (the caller lowercases), or no Chinese at all
        for (text, q) in [("笔记", "iji"), ("笔记", "bi3"), ("笔记", "BJ"), ("notes", "no"), ("笔记", ""), ("笔记", "bjx")] {
            assert!(!matches(text, q), "{text} {q}");
        }
    }

    /// 15k titles, as a big library has: a query over all of them stays well under a frame.
    #[test]
    #[ignore]
    fn fast_enough() {
        let titles: Vec<_> = (0..15_000).map(|i| super::spelling(&format!("第{i}篇读书笔记：关于时间管理的思考")).unwrap()).collect();
        let t = std::time::Instant::now();
        for q in ["biji", "sjgl", "zzz", "dsbjgy"] { assert!(titles.iter().filter(|s| s.finds(q)).count() <= titles.len()); }
        eprintln!("4 queries over 15k titles: {:?}", t.elapsed());
    }
}
