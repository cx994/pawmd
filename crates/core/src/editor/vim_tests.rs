//! Vim 编辑模式 against Vim itself (`:help motion.txt`, `change.txt`, `visual.txt`): every
//! command the state machine supports, in mixed Chinese / English text, emoji, empty lines, the
//! document's edges and in headings, lists, quotes, table cells and code blocks. What differs
//! from Vim on purpose (blocks for lines, `s` for Flash) is said where it is tested.

use super::*;
use crate::docxml::parse;
use crate::editor::core::*;
use crate::model::*;

/// A document from DocxXML body markup; `|` in the text marks the caret (removed).
fn doc(body: &str) -> (Core, VimState) {
    let mut c = Core::new(parse(&format!("<title>标题</title>{body}")).unwrap());
    for u in c.units().into_iter().filter(|u| u.text) {
        if let Some(i) = c.text_of(u.id).unwrap().text.find('|') {
            c.text_mut(u.id).unwrap().replace(i..i + 1, &RichText::default());
            c.sel = Selection::caret(Pos::new(u.id, i));
            break;
        }
    }
    let mut v = VimState::default();
    v.enter_normal(&mut c);
    (c, v)
}

/// Paragraphs, one per line; `|` marks the caret.
fn paras(lines: &[&str]) -> (Core, VimState) {
    doc(&lines.iter().map(|l| format!("<p>{l}</p>")).collect::<String>())
}

/// Keys as Vim writes them: `<esc>`, `<cr>`, `<bs>`, `<C-r>`, `<space>`; anything else one char each.
/// Text typed in Insert goes in as the input handler does it.
fn keys(c: &mut Core, v: &mut VimState, s: &str) {
    let mut rest = s;
    while let Some(ch) = rest.chars().next() {
        if ch == '<' && let Some(end) = rest.find('>') && end > 1 {
            let name = &rest[1..end];
            rest = &rest[end + 1..];
            let k = match name {
                "esc" => VimKey::named("escape"),
                "cr" => VimKey::named("enter"),
                "bs" => VimKey::named("backspace"),
                "space" => VimKey { key: "space".into(), ch: Some(' '), ctrl: false, shift: false, alt: false },
                n if n.starts_with("C-") => VimKey::ctrl_char(n[2..].chars().next().unwrap()),
                _ => panic!("key <{name}>"),
            };
            if v.mode == VimMode::Insert && k.key == "enter" {
                c.enter();
                v.note_inserted_key(InsertKey::Enter);
                continue;
            }
            if v.mode == VimMode::Insert && k.key == "backspace" {
                c.backspace();
                v.note_inserted_key(InsertKey::Backspace);
                continue;
            }
            press(c, v, k);
            continue;
        }
        rest = &rest[ch.len_utf8()..];
        if v.mode == VimMode::Insert {
            // As `Editor::type_text` does it: the keystroke, then the Markdown shortcuts.
            let s = ch.to_string();
            replay_typed(c, &[Typed::Text(s.clone())]);
            v.note_inserted_text(&s);
        } else {
            press(c, v, VimKey::char(ch));
        }
    }
}

/// One key, with `j` / `k` done as the view does them (by logical lines here: no layout).
fn press(c: &mut Core, v: &mut VimState, k: VimKey) {
    if let Some(VimViewCmd::MoveVertical { count, down, extend }) = v.handle_key(c, k).view_cmd {
        let mut p = c.sel.head;
        for _ in 0..count { p = step_motion(c, p, if down { &Motion::Down } else { &Motion::Up }, false); }
        if extend { c.sel.head = p } else { c.sel = Selection::caret(p) }
        v.post_vertical_move(c);
    }
}

fn texts(c: &Core) -> Vec<String> {
    c.units().into_iter().filter(|u| u.text && u.id != TITLE).map(|u| c.text_of(u.id).unwrap().text.clone()).collect()
}

/// The caret's block text with `|` where the caret is.
fn at(c: &Core) -> String {
    let h = c.sel.head;
    let t = c.text_of(h.block).map(|t| t.text.clone()).unwrap_or_default();
    format!("{}|{}", &t[..h.offset], &t[h.offset..])
}

/// How many undo steps the history holds.
fn undo_steps(c: &Core) -> usize {
    let mut c = c.clone();
    let mut n = 0;
    while c.undo() { n += 1; }
    n
}

fn run(lines: &[&str], k: &str) -> (Core, VimState) {
    let (mut c, mut v) = paras(lines);
    keys(&mut c, &mut v, k);
    (c, v)
}

// ------------------------------------------------------------------ motions

#[test]
fn h_l_stay_in_the_line_and_on_characters() {
    let (c, _) = run(&["中|文 ab"], "lll");
    assert_eq!(at(&c), "中文 a|b");
    let (c, _) = run(&["中文 a|b"], "l");
    assert_eq!(at(&c), "中文 a|b", "l stops on the last character");
    let (c, _) = run(&["|中文"], "h");
    assert_eq!(at(&c), "|中文");
    // Emoji with a skin tone is one character.
    let (c, _) = run(&["a|👍🏽b"], "l");
    assert_eq!(at(&c), "a👍🏽|b");
    let (c, _) = run(&["a👍🏽|b"], "h");
    assert_eq!(at(&c), "a|👍🏽b");
    let (c, _) = run(&["abc|def"], "2h");
    assert_eq!(at(&c), "a|bcdef");
    let (c, _) = run(&["ab|cdef"], "9l");
    assert_eq!(at(&c), "abcde|f");
    // Backspace moves left as `h` does.
    let (c, _) = run(&["ab|c"], "<bs>");
    assert_eq!(at(&c), "a|bc");
}

#[test]
fn w_b_e_words_punctuation_and_cjk() {
    let (c, _) = run(&["|foo.bar baz"], "w");
    assert_eq!(at(&c), "foo|.bar baz");
    let (c, _) = run(&["|foo.bar baz"], "W");
    assert_eq!(at(&c), "foo.bar |baz");
    let (c, _) = run(&["|hello 世界 👍 end"], "www");
    assert_eq!(at(&c), "hello 世界 👍 |end");
    let (c, _) = run(&["foo.bar ba|z"], "b");
    assert_eq!(at(&c), "foo.bar |baz");
    let (c, _) = run(&["foo.bar |baz"], "b");
    assert_eq!(at(&c), "foo.|bar baz");
    let (c, _) = run(&["foo.bar |baz"], "B");
    assert_eq!(at(&c), "|foo.bar baz");
    // One-letter words (and a lone emoji) are words for `b`.
    let (c, _) = run(&["a b |c"], "b");
    assert_eq!(at(&c), "a |b c");
    let (c, _) = run(&["x 😀 |y"], "b");
    assert_eq!(at(&c), "x |😀 y");
    let (c, _) = run(&["|ab cd"], "e");
    assert_eq!(at(&c), "a|b cd");
    let (c, _) = run(&["a|b cd"], "e");
    assert_eq!(at(&c), "ab c|d");
    let (c, _) = run(&["|a.b c"], "E");
    assert_eq!(at(&c), "a.|b c");
    let (c, _) = run(&["|one two three four"], "3w");
    assert_eq!(at(&c), "one two three |four");
    let (c, _) = run(&["one two three fou|r"], "2b");
    assert_eq!(at(&c), "one two |three four");
}

#[test]
fn w_b_e_cross_lines_and_blocks() {
    let (c, _) = run(&["one tw|o", "three"], "w");
    assert_eq!(at(&c), "|three");
    let (c, _) = run(&["one", "|three"], "b");
    assert_eq!(at(&c), "|one");
    let (c, _) = run(&["on|e", "three"], "e");
    assert_eq!(at(&c), "thre|e");
    // `e` into a block starting with a one-letter word stops on it.
    let (c, _) = run(&["on|e", "a b"], "e");
    assert_eq!(at(&c), "|a b");
    // An empty line is a word for `w` and `b`.
    let (c, _) = run(&["on|e", "", "two"], "w");
    assert_eq!(at(&c), "|");
    // Inside one block's soft-broken lines too.
    let (c, _) = run(&["ab c|d<br/>ef"], "w");
    assert_eq!(at(&c), "ab cd\n|ef");
    let (c, _) = run(&["ab cd<br/>|ef"], "b");
    assert_eq!(at(&c), "ab |cd\nef");
    // The document's last word: `w` stays, nothing past the end.
    let (c, _) = run(&["one tw|o"], "w");
    assert_eq!(at(&c), "one tw|o");
    // The title is the first line (as for `k`): `b` goes on into it.
    let (c, _) = run(&["|one"], "b");
    assert_eq!(c.sel.head, Pos::new(TITLE, 0));
}

#[test]
fn line_motions_0_caret_dollar() {
    let (c, _) = run(&["  ab c|d"], "0");
    assert_eq!(at(&c), "|  ab cd");
    let (c, _) = run(&["  ab c|d"], "^");
    assert_eq!(at(&c), "  |ab cd");
    let (c, _) = run(&["|  中文👍"], "$");
    assert_eq!(at(&c), "  中文|👍");
    let (c, _) = run(&["|ab<br/>cd"], "$");
    assert_eq!(at(&c), "a|b\ncd");
    // `2$`: the end of the next line.
    let (c, _) = run(&["|ab<br/>cd"], "2$");
    assert_eq!(at(&c), "ab\nc|d");
    let (c, _) = run(&["|"], "$");
    assert_eq!(at(&c), "|");
}

#[test]
fn gg_and_g_with_counts() {
    let (c, _) = run(&["one", "two", "thr|ee"], "gg");
    assert_eq!(at(&c), "|one");
    let (c, _) = run(&["o|ne", "two", "three"], "G");
    assert_eq!(at(&c), "|three");
    // `{count}G` / `{count}gg`: that line (a block is a line).
    let (c, _) = run(&["o|ne", "two", "three"], "2G");
    assert_eq!(at(&c), "|two");
    let (c, _) = run(&["one", "two", "thr|ee"], "2gg");
    assert_eq!(at(&c), "|two");
    let (c, _) = run(&["one", "two", "thr|ee"], "9G");
    assert_eq!(at(&c), "|three");
    // To the first non-blank, as Vim's `G` / `gg` (startofline).
    let (mut c, mut v) = doc(r#"<p>o|ne</p><pre lang="text"><code>  x</code></pre>"#);
    keys(&mut c, &mut v, "G");
    assert_eq!(at(&c), "  |x");
}

#[test]
fn paragraph_motions() {
    let (c, _) = run(&["o|ne", "two", "", "three", "", "four"], "}");
    assert_eq!(at(&c), "|");
    let (c, v) = run(&["o|ne", "two", "", "three", "", "four"], "2}");
    assert_eq!(texts(&c)[4], "");
    assert_eq!(c.sel.head.block, c.units()[5].id);
    let _ = v;
    let (c, _) = run(&["one", "", "two", "thr|ee"], "{");
    assert_eq!(c.sel.head.block, c.units()[2].id);
    let (c, _) = run(&["o|ne", "two"], "}");
    assert_eq!(at(&c), "tw|o", "no blank line below: the last line's end");
}

#[test]
fn heading_motions() {
    let (mut c, mut v) = doc("<p>a|b</p><h1>H1</h1><p>x</p><h2>H2</h2><p>y</p>");
    keys(&mut c, &mut v, "]h");
    assert_eq!(at(&c), "|H1");
    keys(&mut c, &mut v, "]h");
    assert_eq!(at(&c), "|H2");
    keys(&mut c, &mut v, "]h");
    assert_eq!(at(&c), "|H2", "no heading below: stays");
    keys(&mut c, &mut v, "2[h");
    assert_eq!(c.sel.head.block, TITLE, "the title is the first heading");
    keys(&mut c, &mut v, "2]h");
    assert_eq!(at(&c), "|H2");
}

#[test]
fn find_and_till_with_repeat() {
    let (c, _) = run(&["|a,b,c,d"], "f,");
    assert_eq!(at(&c), "a|,b,c,d");
    let (c, _) = run(&["|a,b,c,d"], "2f,");
    assert_eq!(at(&c), "a,b|,c,d");
    let (c, _) = run(&["|a,b,c,d"], "f,;;");
    assert_eq!(at(&c), "a,b,c|,d");
    let (c, _) = run(&["|a,b,c,d"], "f,;;,");
    assert_eq!(at(&c), "a,b|,c,d");
    let (c, _) = run(&["a,b,c,|d"], "F,");
    assert_eq!(at(&c), "a,b,c|,d");
    let (c, _) = run(&["|a,b,c,d"], "t,");
    assert_eq!(at(&c), "|a,b,c,d", "t on the character before the target stays");
    let (c, _) = run(&["|ab,c,d"], "t,");
    assert_eq!(at(&c), "a|b,c,d");
    // `;` after `t` goes to before the next match, not stuck before this one (cpo without `;`).
    let (c, _) = run(&["|ab,c,d"], "t,;");
    assert_eq!(at(&c), "ab,|c,d");
    let (c, _) = run(&["a,b,c|d"], "T,;");
    assert_eq!(at(&c), "a,|b,cd");
    // Chinese, full width and emoji targets; no match leaves the caret.
    let (c, _) = run(&["|中文，英文"], "f，");
    assert_eq!(at(&c), "中文|，英文");
    let (c, _) = run(&["|ab😀c"], "f😀");
    assert_eq!(at(&c), "ab|😀c");
    let (c, _) = run(&["|abc"], "fz");
    assert_eq!(at(&c), "|abc");
    // Only within the line.
    let (c, _) = run(&["|ab<br/>c,"], "f,");
    assert_eq!(at(&c), "|ab\nc,");
}

// ------------------------------------------------------------------ operators

#[test]
fn d_with_motions() {
    assert_eq!(texts(&run(&["|one two three"], "dw").0), ["two three"]);
    assert_eq!(texts(&run(&["|one two three"], "d2w").0), ["three"]);
    assert_eq!(texts(&run(&["|one two three"], "2dw").0), ["three"]);
    // Counts multiply: 2d2w deletes four words.
    assert_eq!(texts(&run(&["|a b c d e"], "2d2w").0), ["e"]);
    assert_eq!(texts(&run(&["|one two three"], "de").0), [" two three"]);
    assert_eq!(texts(&run(&["one tw|o three"], "db").0), ["one o three"]);
    assert_eq!(texts(&run(&["ab|cd"], "d0").0), ["cd"]);
    assert_eq!(texts(&run(&["ab|cd"], "d$").0), ["ab"]);
    assert_eq!(texts(&run(&["  ab|cd"], "d^").0), ["  cd"]);
    assert_eq!(texts(&run(&["|a,b,c"], "df,").0), ["b,c"]);
    assert_eq!(texts(&run(&["|a,b,c"], "dt,").0), [",b,c"]);
    assert_eq!(texts(&run(&["a,b|,c"], "dF,").0), ["a,c"]);
    assert_eq!(texts(&run(&["a,b|,c"], "dT,").0), ["a,,c"]);
    assert_eq!(texts(&run(&["ab|c"], "dl").0), ["ab"]);
    assert_eq!(texts(&run(&["ab|c"], "dh").0), ["ac"]);
    // `dw` on a line's last word keeps the line break (Vim's special case).
    assert_eq!(texts(&run(&["one tw|o", "next"], "dw").0), ["one tw", "next"]);
    assert_eq!(texts(&run(&["one |two", "next"], "dw").0), ["one ", "next"]);
    assert_eq!(texts(&run(&["中文|English mix"], "dw").0), ["中文mix"]);
    // A motion that fails deletes nothing.
    assert_eq!(texts(&run(&["|abc"], "dfz").0), ["abc"]);
}

#[test]
fn linewise_operators_dd_yy_cc_and_counts() {
    let (c, v) = run(&["one", "t|wo", "three"], "dd");
    assert_eq!(texts(&c), ["one", "three"]);
    assert!(v.register.linewise);
    assert_eq!(at(&c), "|three");
    let (c, _) = run(&["one", "two", "thr|ee"], "dd");
    assert_eq!(texts(&c), ["one", "two"]);
    assert_eq!(at(&c), "|two", "dd on the last line goes up");
    let (c, _) = run(&["o|ne", "two", "three"], "2dd");
    assert_eq!(texts(&c), ["three"]);
    let (c, _) = run(&["o|ne", "two", "three"], "d2d");
    assert_eq!(texts(&c), ["three"]);
    let (c, _) = run(&["o|ne", "two"], "5dd");
    assert_eq!(texts(&c), [""], "more lines than there are: all of them, the page keeps one empty line");
    let (c, _) = run(&["o|ne", "two", "three"], "dj");
    assert_eq!(texts(&c), ["three"]);
    let (c, _) = run(&["one", "two", "thr|ee"], "dk");
    assert_eq!(texts(&c), ["one"]);
    let (c, _) = run(&["one", "t|wo", "three"], "dG");
    assert_eq!(texts(&c), ["one"]);
    let (c, _) = run(&["one", "t|wo", "three"], "dgg");
    assert_eq!(texts(&c), ["three"]);
    // yy keeps the caret where it is, a count too.
    let (c, v) = run(&["one", "t|wo", "three"], "2yy");
    assert_eq!(at(&c), "t|wo");
    assert_eq!(v.register.text, "two\nthree");
    let (c, v) = run(&["one", "t|wo"], "Y");
    assert_eq!(at(&c), "t|wo");
    assert!(v.register.linewise);
    let (c, v) = run(&["one", "t|wo"], "yk");
    assert_eq!(c.sel.head.block, c.units()[1].id, "yk goes to the upper line");
    assert_eq!(v.register.text, "one\ntwo");
    // cc keeps the block (its kind) and leaves Insert on the empty line.
    let (mut c, mut v) = doc("<h2>he|ading</h2>");
    keys(&mut c, &mut v, "ccnew<esc>");
    assert!(matches!(c.block(c.sel.head.block).unwrap().kind, BlockKind::Heading { level: 2, .. }));
    assert_eq!(texts(&c), ["new"]);
    let (c, v) = run(&["o|ne", "two", "three"], "2ccx<esc>");
    assert_eq!(texts(&c), ["x", "three"]);
    assert_eq!(v.mode, VimMode::Normal);
    let (c, _) = run(&["o|ne", "two"], "Sx<esc>");
    assert_eq!(texts(&c), ["x", "two"]);
}

#[test]
fn dd_in_a_code_block_takes_one_line_and_goes_to_its_first_non_blank() {
    let (mut c, mut v) = doc(r#"<pre lang="rust"><code>fn a() {
    l|et x = 1;
    let y = 2;
}</code></pre>"#);
    keys(&mut c, &mut v, "dd");
    assert_eq!(texts(&c), ["fn a() {\n    let y = 2;\n}"]);
    assert_eq!(at(&c), "fn a() {\n    |let y = 2;\n}");
    keys(&mut c, &mut v, "p");
    assert_eq!(texts(&c), ["fn a() {\n    let y = 2;\n    let x = 1;\n}"]);
    assert_eq!(at(&c), "fn a() {\n    let y = 2;\n    |let x = 1;\n}", "p of a line: the caret on its first non-blank");
    keys(&mut c, &mut v, "2dd");
    assert_eq!(texts(&c), ["fn a() {\n    let y = 2;"]);
}

#[test]
fn c_with_motions_and_cw() {
    let (c, v) = run(&["|one two"], "cwONE<esc>");
    assert_eq!(texts(&c), ["ONE two"]);
    assert_eq!(v.mode, VimMode::Normal);
    let (c, _) = run(&["|one two"], "c2wX<esc>");
    assert_eq!(texts(&c), ["X"]);
    let (c, _) = run(&["one |two"], "C!<esc>");
    assert_eq!(texts(&c), ["one !"]);
    let (c, _) = run(&["one t|wo"], "c$!<esc>");
    assert_eq!(texts(&c), ["one t!"]);
    let (c, _) = run(&["中|文字"], "clX<esc>");
    assert_eq!(texts(&c), ["中X字"]);
}

#[test]
fn y_and_p_charwise_keep_formatting_and_objects() {
    let (mut c, mut v) = doc("<p>|<b>bold</b> plain</p>");
    keys(&mut c, &mut v, "yiw$p");
    let t = c.text_of(c.sel.head.block).unwrap().clone();
    assert_eq!(t.text, "bold plainbold");
    assert!(t.marks_at(t.len() - 1).bold, "the pasted word is bold as it was");
    // x / p swaps two characters (xp), the caret on the pasted one.
    let (c, _) = run(&["|ab"], "xp");
    assert_eq!(at(&c), "b|a");
    // An equation is one character; x / P brings the object back, not its source as text.
    let (mut c, mut v) = doc("<p>|<latex>E=mc^2</latex>x</p>");
    keys(&mut c, &mut v, "xP");
    let t = c.text_of(c.sel.head.block).unwrap();
    assert_eq!(t.text, "\u{fffc}x");
    assert!(t.spans().any(|(_, m)| m.inline.is_some()), "still an equation");
    // P puts before the caret; the caret on the last pasted character.
    let (c, _) = run(&["|ab cd"], "yw$P");
    assert_eq!(at(&c), "ab cab| d");
}

#[test]
fn p_counts_and_linewise_places() {
    let (c, _) = run(&["|ab"], "yl3p");
    assert_eq!(at(&c), "aaa|ab");
    let (c, _) = run(&["|one", "two"], "yy2p");
    assert_eq!(texts(&c), ["one", "one", "one", "two"]);
    let (c, _) = run(&["one", "|two"], "yyP");
    assert_eq!(texts(&c), ["one", "two", "two"]);
    assert_eq!(c.sel.head.block, c.units()[2].id);
    // A heading yanked with yy comes back as a heading.
    let (mut c, mut v) = doc("<h1>|Head</h1><p>x</p>");
    keys(&mut c, &mut v, "yyjp");
    assert!(matches!(c.block(c.units()[3].id).unwrap().kind, BlockKind::Heading { level: 1, .. }));
    // Linewise in the title: the line goes below it, never into it as a line break.
    let (mut c, mut v) = paras(&["|one", "two"]);
    keys(&mut c, &mut v, "yygg");
    c.sel = Selection::caret(Pos::new(TITLE, 0));
    keys(&mut c, &mut v, "p");
    assert_eq!(c.doc.title.text, "标题");
    assert_eq!(texts(&c), ["one", "one", "two"]);
    keys(&mut c, &mut v, "u");
    c.sel = Selection::caret(Pos::new(TITLE, 0));
    keys(&mut c, &mut v, "P");
    assert_eq!(c.doc.title.text, "标题");
    assert_eq!(texts(&c), ["one", "two"], "nothing goes above the title");
}

#[test]
fn x_and_capital_x() {
    let (c, v) = run(&["a|bc"], "x");
    assert_eq!(at(&c), "a|c");
    assert_eq!(v.register.text, "b");
    let (c, _) = run(&["a|bc"], "5x");
    assert_eq!(at(&c), "|a", "x stops at the line's end, the caret back on a character");
    let (c, _) = run(&["ab|c"], "X");
    assert_eq!(at(&c), "a|c");
    let (c, _) = run(&["ab|c"], "5X");
    assert_eq!(at(&c), "|c");
    let (c, _) = run(&["|ab"], "X");
    assert_eq!(at(&c), "|ab");
    let (c, _) = run(&["|"], "x");
    assert_eq!(texts(&c), [""]);
    let (c, _) = run(&["|👍🏽中"], "x");
    assert_eq!(at(&c), "|中");
    // Not across a soft line break.
    let (c, _) = run(&["a|b<br/>c"], "3x");
    assert_eq!(texts(&c), ["a\nc"]);
}

#[test]
fn d_c_y_capitals_to_line_end() {
    let (c, v) = run(&["ab|cd"], "D");
    assert_eq!(at(&c), "a|b");
    assert_eq!(v.register.text, "cd");
    let (c, _) = run(&["ab|cd<br/>ef<br/>gh"], "2D");
    assert_eq!(texts(&c), ["ab\ngh"]);
    let (c, _) = run(&["|"], "D");
    assert_eq!(texts(&c), [""]);
}

#[test]
fn indent_and_outdent() {
    let (mut c, mut v) = doc("<ul><li>a</li><li>|b</li><li>c</li></ul>");
    keys(&mut c, &mut v, ">>");
    assert_eq!(c.doc.blocks[0].children.len(), 1);
    keys(&mut c, &mut v, "<<");
    assert_eq!(c.doc.blocks[0].children.len(), 0);
    let (mut c, mut v) = doc("<ul><li>a</li><li>|b</li><li>c</li></ul>");
    keys(&mut c, &mut v, "2>>");
    assert_eq!(c.doc.blocks.len(), 1, "both b and c go under a");
    assert_eq!(c.doc.blocks[0].children.len(), 2);
    // Code: four spaces a line, not on empty lines; < takes a tab too; the caret on the first non-blank.
    let (mut c, mut v) = doc(r#"<pre lang="text"><code>|a

b</code></pre>"#);
    keys(&mut c, &mut v, "3>>");
    assert_eq!(texts(&c), ["    a\n\n    b"]);
    assert_eq!(at(&c), "    |a\n\n    b");
    keys(&mut c, &mut v, "3<<");
    assert_eq!(texts(&c), ["a\n\nb"]);
    let (mut c, mut v) = doc("<pre lang=\"text\"><code>\t|a</code></pre>");
    keys(&mut c, &mut v, "<<");
    assert_eq!(texts(&c), ["a"]);
    // >> where nothing can move leaves no undo step behind.
    let (c, _) = run(&["|a"], ">>");
    assert_eq!(undo_steps(&c), 0);
}

#[test]
fn replace_toggle_case_and_join() {
    let (c, _) = run(&["|abc"], "rx");
    assert_eq!(at(&c), "|xbc");
    let (c, _) = run(&["|abc"], "3rx");
    assert_eq!(at(&c), "xx|x");
    let (c, _) = run(&["|abc"], "4rx");
    assert_eq!(texts(&c), ["abc"], "not enough characters: nothing");
    let (c, _) = run(&["|中文"], "r字");
    assert_eq!(texts(&c), ["字文"]);
    assert_eq!(undo_steps(&c), 1);
    let (c, _) = run(&["|aB中c"], "4~");
    assert_eq!(at(&c), "Ab中|C");
    assert_eq!(undo_steps(&c), 1);
    // J: one space between, leading blanks of the next line dropped.
    let (c, _) = run(&["|one", "  two"], "J");
    assert_eq!(texts(&c), ["one two"]);
    assert_eq!(at(&c), "one| two");
    let (c, _) = run(&["|one ", "two"], "J");
    assert_eq!(texts(&c), ["one two"]);
    let (c, _) = run(&["|one", ""], "J");
    assert_eq!(texts(&c), ["one"]);
    let (c, _) = run(&["|a", "b", "c", "d"], "3J");
    assert_eq!(texts(&c), ["a b c", "d"]);
    let (c, _) = run(&["|a<br/>  b"], "J");
    assert_eq!(texts(&c), ["a b"]);
    let (c, _) = run(&["|a", "b"], "J");
    assert_eq!(undo_steps(&c), 1);
    // The last line: nothing to join.
    let (c, _) = run(&["|a"], "J");
    assert_eq!(texts(&c), ["a"]);
    assert_eq!(undo_steps(&c), 0);
}

#[test]
fn j_does_not_pull_the_next_table_cell_in() {
    let (mut c, mut v) = doc("<table><tbody><tr><td><p>|a</p></td><td><p>b</p></td></tr></tbody></table><p>x</p>");
    keys(&mut c, &mut v, "J");
    assert_eq!(texts(&c), ["a", "b", "x"]);
    assert_eq!(undo_steps(&c), 0);
}

// ------------------------------------------------------------------ text objects

#[test]
fn word_objects() {
    assert_eq!(texts(&run(&["one t|wo three"], "diw").0), ["one  three"]);
    assert_eq!(texts(&run(&["one t|wo three"], "daw").0), ["one three"]);
    assert_eq!(texts(&run(&["one t|wo"], "daw").0), ["one"], "no space after: the one before goes");
    assert_eq!(texts(&run(&["one|  two"], "daw").0), ["one"], "on blanks: the blanks and the next word");
    assert_eq!(texts(&run(&["one|  two"], "diw").0), ["onetwo"]);
    assert_eq!(texts(&run(&["a.b|.c d"], "diW").0), [" d"]);
    assert_eq!(texts(&run(&["中文|English"], "diw").0), [""], "letters and Han characters are one word");
    assert_eq!(texts(&run(&["你好，世|界。"], "diw").0), ["你好，。"]);
    assert_eq!(texts(&run(&["a 👍|🏽 b"], "diw").0), ["a  b"]);
}

#[test]
fn quote_objects() {
    assert_eq!(texts(&run(&[r#"say("he|llo")"#], "di\"").0), [r#"say("")"#]);
    assert_eq!(texts(&run(&[r#"say("he|llo")"#], "da\"").0), ["say()"]);
    assert_eq!(texts(&run(&[r#"x = "a|b" + y"#], "da\"").0), ["x = + y"], "a\" takes the blanks after it");
    assert_eq!(texts(&run(&["it's 'qu|oted' ok"], "di'").0), ["it's '' ok"], "quote pairs count from the line's start (Vim)");
    assert_eq!(texts(&run(&["a `co|de` b"], "di`").0), ["a `` b"]);
    assert_eq!(texts(&run(&[r#"|x "first" y"#], "di\"").0), [r#"x "" y"#], "before the quotes: the first pair after the caret");
    assert_eq!(texts(&run(&[r#"s = "a\"|b" c"#], "di\"").0), [r#"s = "" c"#], "an escaped quote is not a quote");
    assert_eq!(texts(&run(&["“中|文”"], "di\"").0), ["“中文”"], "curly quotes are not \"");
}

#[test]
fn bracket_objects() {
    assert_eq!(texts(&run(&["f(a, (b|), c)"], "di(").0), ["f(a, (), c)"]);
    assert_eq!(texts(&run(&["f(a, (b), |c)"], "di(").0), ["f()"]);
    assert_eq!(texts(&run(&["f(a, (b), |c)"], "da(").0), ["f"]);
    assert_eq!(texts(&run(&["f(a|b)"], "dib").0), ["f()"]);
    assert_eq!(texts(&run(&["x[1|2]"], "di[").0), ["x[]"]);
    assert_eq!(texts(&run(&["x[1|2]"], "da]").0), ["x"]);
    assert_eq!(texts(&run(&["{a|b}"], "di{").0), ["{}"]);
    assert_eq!(texts(&run(&["{a|b}"], "diB").0), ["{}"]);
    assert_eq!(texts(&run(&["&lt;a|b&gt;"], "di<").0), ["<>"]);
    assert_eq!(texts(&run(&["|(ab)"], "di(").0), ["()"], "on the bracket itself");
    assert_eq!(texts(&run(&["ab|c (d)"], "di(").0), ["abc (d)"], "not inside: nothing");
    assert_eq!(texts(&run(&["（中|文）"], "di(").0), ["（中文）"]);
}

#[test]
fn bracket_objects_span_lines_in_code() {
    let (mut c, mut v) = doc(r#"<pre lang="rust"><code>fn a() {
    let x = 1;
    l|et y = 2;
}</code></pre>"#);
    keys(&mut c, &mut v, "di{");
    assert_eq!(texts(&c), ["fn a() {\n}"], "i{{ over whole lines leaves the braces on their lines");
    keys(&mut c, &mut v, "u");
    keys(&mut c, &mut v, "da{");
    assert_eq!(texts(&c), ["fn a() "]);
    let (mut c, mut v) = doc(r#"<pre lang="rust"><code>call(a,
  b|)</code></pre>"#);
    keys(&mut c, &mut v, "di(");
    assert_eq!(texts(&c), ["call()"]);
}

#[test]
fn text_objects_in_visual_mode() {
    let (mut c, mut v) = paras(&["one t|wo three"]);
    keys(&mut c, &mut v, "viw");
    assert_eq!(v.mode, VimMode::VisualChar);
    keys(&mut c, &mut v, "d");
    assert_eq!(texts(&c), ["one  three"]);
    let (mut c, mut v) = paras(&["f(a|b)"]);
    keys(&mut c, &mut v, "vi(y");
    assert_eq!(v.register.text, "ab");
    assert_eq!(at(&c), "f(|ab)", "after y the caret goes to the start");
}

// ------------------------------------------------------------------ visual

#[test]
fn visual_char_operators() {
    let (c, v) = run(&["a|bcd"], "vly");
    assert_eq!(v.register.text, "bc");
    assert_eq!(at(&c), "a|bcd");
    let (c, v) = run(&["abc|d"], "vhy");
    assert_eq!(v.register.text, "cd");
    assert_eq!(at(&c), "ab|cd", "y goes to the selection's start");
    let (c, _) = run(&["a|bcd"], "vld");
    assert_eq!(at(&c), "a|d");
    let (c, _) = run(&["a|bcd"], "vlx");
    assert_eq!(texts(&c), ["ad"]);
    let (c, v) = run(&["a|bcd"], "vlcX<esc>");
    assert_eq!(texts(&c), ["aXd"]);
    assert_eq!(v.mode, VimMode::Normal);
    // o swaps the ends; the selection grows from the other end.
    let (c, _) = run(&["ab|cd"], "vlohd");
    assert_eq!(texts(&c), ["a"]);
    // Across blocks.
    let (mut c, mut v) = paras(&["o|ne", "two"]);
    keys(&mut c, &mut v, "v");
    c.sel.head = Pos::new(c.units()[2].id, 1);
    keys(&mut c, &mut v, "d");
    assert_eq!(texts(&c), ["oo"]);
    // `$` in Visual takes the line's last character.
    let (c, _) = run(&["a|bc"], "v$d");
    assert_eq!(texts(&c), ["a"]);
    // A count before a motion.
    let (c, _) = run(&["|one two three"], "v2ed");
    assert_eq!(texts(&c), [" three"]);
}

#[test]
fn visual_line_operators() {
    let (mut c, mut v) = paras(&["one", "t|wo", "three", "four"]);
    keys(&mut c, &mut v, "V");
    c.sel.head = Pos::new(c.units()[3].id, 0);
    keys(&mut c, &mut v, "y");
    assert!(v.register.linewise);
    assert_eq!(v.register.blocks.len(), 2);
    assert_eq!(c.sel.head.block, c.units()[2].id, "y: back to the top line");
    keys(&mut c, &mut v, "Gp");
    assert_eq!(texts(&c), ["one", "two", "three", "four", "two", "three"]);
    let (c, _) = run(&["one", "t|wo", "three"], "Vd");
    assert_eq!(texts(&c), ["one", "three"]);
    let (c, _) = run(&["one", "t|wo", "three"], "VcX<esc>");
    assert_eq!(texts(&c), ["one", "X", "three"]);
    let (mut c, mut v) = doc("<ul><li>a</li><li>|b</li><li>c</li></ul>");
    keys(&mut c, &mut v, "V");
    c.sel.head = Pos::new(c.units()[3].id, 0);
    keys(&mut c, &mut v, ">");
    assert_eq!(c.doc.blocks[0].children.len(), 2);
    assert_eq!(v.mode, VimMode::Normal);
    // v and V switch between each other; again leaves Visual.
    let (_, v) = run(&["|a"], "vV");
    assert_eq!(v.mode, VimMode::VisualLine);
    let (_, v) = run(&["|a"], "VV");
    assert_eq!(v.mode, VimMode::Normal);
    let (_, v) = run(&["|a"], "v<esc>");
    assert_eq!(v.mode, VimMode::Normal);
}

// ------------------------------------------------------------------ insert, undo, repeat

#[test]
fn insert_entries() {
    assert_eq!(at(&run(&["a|bc"], "iX<esc>").0), "a|Xbc");
    assert_eq!(at(&run(&["a|bc"], "aX<esc>").0), "ab|Xc");
    assert_eq!(at(&run(&["  a|bc"], "IX<esc>").0), "  |Xabc");
    assert_eq!(at(&run(&["a|bc"], "AX<esc>").0), "abc|X");
    assert_eq!(at(&run(&["|"], "aX<esc>").0), "|X");
    let (c, _) = run(&["a|bc", "z"], "oX<esc>");
    assert_eq!(texts(&c), ["abc", "X", "z"]);
    let (c, _) = run(&["a|bc"], "OX<esc>");
    assert_eq!(texts(&c), ["X", "abc"]);
    // o / O in a list make another item (and on an empty one too).
    let (mut c, mut v) = doc("<ul><li>a|</li></ul>");
    keys(&mut c, &mut v, "ob<esc>Oc<esc>");
    assert_eq!(texts(&c), ["a", "c", "b"]);
    assert!(c.doc.blocks.iter().all(|b| matches!(b.kind, BlockKind::Bullet)), "{:?}", c.doc.blocks);
    let (mut c, mut v) = doc("<ul><li>|</li></ul>");
    keys(&mut c, &mut v, "ob<esc>");
    assert!(c.doc.blocks.iter().all(|b| matches!(b.kind, BlockKind::Bullet)), "{:?}", c.doc.blocks);
    // Esc steps back onto the last typed character, never off the line's start.
    assert_eq!(at(&run(&["|"], "i<esc>").0), "|");
    assert_eq!(at(&run(&["ab|"], "A<esc>").0), "a|b");
    // A count repeats what was typed.
    assert_eq!(texts(&run(&["|"], "3ia<esc>").0), ["aaa"]);
    assert_eq!(texts(&run(&["|x"], "2Aab<esc>").0), ["xabab"]);
    let (c, _) = run(&["|x"], "2oy<esc>");
    assert_eq!(texts(&c), ["x", "y", "y"]);
}

#[test]
fn one_change_is_one_undo_step() {
    for k in ["x", "dd", "dw", "D", "J", "p", "P", "~", "rX", "2dd", "o<esc>", "O<esc>", "ccnew<esc>", "cwnew<esc>", "Anew<esc>", ">>", "Vd", "vlc!<esc>"] {
        let (mut c, mut v) = paras(&["|one two", "three", "four"]);
        keys(&mut c, &mut v, "yl");
        let before = c.doc.clone();
        keys(&mut c, &mut v, k);
        let steps = undo_steps(&c);
        assert!(steps <= 1, "{k}: {steps} undo steps");
        keys(&mut c, &mut v, "u");
        assert_eq!(texts(&Core::new(before.clone())), texts(&c), "{k}: u takes it back whole");
        if steps == 1 {
            keys(&mut c, &mut v, "<C-r>");
            assert_ne!(c.doc, before, "{k}: ⌃R does it again");
        }
    }
}

#[test]
fn insert_session_is_one_undo_step_however_slowly_typed() {
    let (mut c, mut v) = paras(&["|"]);
    keys(&mut c, &mut v, "ione");
    std::thread::sleep(std::time::Duration::from_millis(750));
    keys(&mut c, &mut v, " two<cr>three");
    std::thread::sleep(std::time::Duration::from_millis(750));
    keys(&mut c, &mut v, "<bs>E<esc>");
    assert_eq!(texts(&c), ["one two", "threE"]);
    keys(&mut c, &mut v, "u");
    assert_eq!(texts(&c), [""]);
    keys(&mut c, &mut v, "<C-r>");
    assert_eq!(texts(&c), ["one two", "threE"]);
    // Two sessions are two steps.
    keys(&mut c, &mut v, "A!<esc>A?<esc>u");
    assert_eq!(texts(&c), ["one two", "threE!"]);
}

#[test]
fn dot_repeats_the_last_change() {
    assert_eq!(texts(&run(&["|abcdef"], "x..").0), ["def"]);
    assert_eq!(texts(&run(&["|abcdef"], "2x.").0), ["ef"]);
    // A count on `.` takes the place of the first count.
    assert_eq!(texts(&run(&["|abcdefg"], "2x3.").0), ["fg"]);
    assert_eq!(texts(&run(&["|a b c d"], "dw.").0), ["c d"]);
    assert_eq!(texts(&run(&["|a", "b", "c"], "dd.").0), ["c"]);
    assert_eq!(texts(&run(&["|one two"], "cwX<esc>w.").0), ["X X"]);
    // An insert with Enter and Backspace in it.
    let (c, _) = run(&["|x", "y"], "oab<bs>c<cr>d<esc>j.");
    assert_eq!(texts(&c), ["x", "ac", "d", "y", "ac", "d"]);
    assert_eq!(texts(&run(&["|a", "b"], "A!<esc>j.").0), ["a!", "b!"]);
    // What the editor makes of what was typed comes again too (`- ` a list item).
    let (c, _) = run(&["|a", "b"], "I- <esc>j.");
    assert_eq!(texts(&c), ["a", "b"]);
    assert!(c.doc.blocks.iter().all(|b| matches!(b.kind, BlockKind::Bullet)), "{:?}", c.doc.blocks);
    // Visual: the same amount of text again.
    assert_eq!(texts(&run(&["|abcdef"], "vld.").0), ["ef"]);
    assert_eq!(texts(&run(&["|a", "b", "c", "d", "e"], "Vjd.").0), ["e"]);
    assert_eq!(texts(&run(&["|abcdef"], "vlcX<esc>l.").0), ["XXef"]);
    // Neither a yank nor a motion is a change.
    assert_eq!(texts(&run(&["|ab cdef"], "xyyw.").0), ["b def"]);
    assert_eq!(texts(&run(&["|ab cdef"], "xyiww.").0), ["b def"]);
    // `.` with nothing to repeat, and after `u`.
    assert_eq!(texts(&run(&["|abc"], ".").0), ["abc"]);
    assert_eq!(texts(&run(&["|abc"], "xu.").0), ["bc"]);
    // `.` leaves nothing pending behind it.
    let (_, v) = run(&["|abcdef"], "vld.");
    assert_eq!((v.pending_op, v.count, v.pending_prefix), (None, None, None));
}

#[test]
fn undo_redo_keys() {
    let (mut c, mut v) = paras(&["|abc"]);
    keys(&mut c, &mut v, "xxx");
    keys(&mut c, &mut v, "uu");
    assert_eq!(texts(&c), ["bc"]);
    keys(&mut c, &mut v, "<C-r>");
    assert_eq!(texts(&c), ["c"]);
    // A count: 2u.
    keys(&mut c, &mut v, "2u");
    assert_eq!(texts(&c), ["abc"]);
    keys(&mut c, &mut v, "2<C-r>");
    assert_eq!(texts(&c), ["c"]);
    // The caret stays on a character after u.
    let (mut c, mut v) = paras(&["ab|c"]);
    keys(&mut c, &mut v, "xu");
    assert_eq!(at(&c), "ab|c");
}

#[test]
fn counts_and_pending_keys() {
    let (_, v) = run(&["|a"], "2d");
    assert_eq!(v.mode_badge_text(), "NORMAL · 2d");
    let (_, v) = run(&["|a"], "2d3");
    assert_eq!(v.mode_badge_text(), "NORMAL · 2d3");
    // Esc drops what is pending.
    let (c, v) = run(&["|abc"], "2d<esc>x");
    assert_eq!(texts(&c), ["bc"]);
    assert_eq!(v.pending_op, None);
    // An operator then a key that is no motion: nothing.
    let (c, v) = run(&["|abc"], "dz");
    assert_eq!(texts(&c), ["abc"]);
    assert_eq!(v.pending_op, None);
    // `0` is a motion unless a count has started.
    let (c, _) = run(&["abcdefghijkl|m"], "0");
    assert_eq!(at(&c), "|abcdefghijklm");
    let (c, _) = run(&["|abcdefghijklm"], "10l");
    assert_eq!(at(&c), "abcdefghij|klm");
}

#[test]
fn register_survives_a_reset_for_another_document() {
    let (mut c, mut v) = paras(&["|one"]);
    keys(&mut c, &mut v, "yy");
    v.reset_for_document();
    let (mut c2, _) = paras(&["|two"]);
    v.enter_normal(&mut c2);
    keys(&mut c2, &mut v, "p");
    assert_eq!(texts(&c2), ["two", "one"]);
    let _ = c;
}

// ------------------------------------------------------------------ blocks

#[test]
fn title_lines() {
    let (mut c, mut v) = paras(&["one"]);
    c.sel = Selection::caret(Pos::new(TITLE, 0));
    keys(&mut c, &mut v, "dd");
    assert_eq!(c.doc.title.text, "", "dd in the title empties it, the title stays");
    keys(&mut c, &mut v, "u");
    assert_eq!(c.doc.title.text, "标题");
    c.sel = Selection::caret(Pos::new(TITLE, 0));
    keys(&mut c, &mut v, "J");
    assert_eq!(c.doc.title.text, "标题", "the body is not joined into the title");
    keys(&mut c, &mut v, "x");
    assert_eq!(c.doc.title.text, "题");
    let (mut c, mut v) = paras(&["one"]);
    c.sel = Selection::caret(Pos::new(TITLE, 0));
    keys(&mut c, &mut v, "oX<esc>");
    assert_eq!(texts(&c), ["X", "one"]);
}

#[test]
fn quotes_callouts_and_columns_keep_their_shape() {
    let (mut c, mut v) = doc("<blockquote><p>a</p><p>|b</p></blockquote><p>z</p>");
    keys(&mut c, &mut v, "dd");
    assert!(matches!(c.doc.blocks[0].kind, BlockKind::Quote) || c.doc.blocks[0].children.iter().any(|b| b.text.text == "a"));
    assert_eq!(texts(&c), ["a", "z"]);
    let (mut c, mut v) = doc("<grid><column width-ratio=\"0.5\"><p>|l</p></column><column width-ratio=\"0.5\"><p>r</p></column></grid>");
    keys(&mut c, &mut v, "dd");
    assert!(super::super::fuzz_tests::check(&c).is_ok(), "{:?}", super::super::fuzz_tests::check(&c));
    keys(&mut c, &mut v, "u");
    assert_eq!(texts(&c), ["l", "r"]);
    let (mut c, mut v) = doc("<callout emoji=\"💡\"><p>|tip</p></callout><p>z</p>");
    keys(&mut c, &mut v, "ddp");
    assert!(super::super::fuzz_tests::check(&c).is_ok());
}

#[test]
fn table_cells() {
    let body = "<table><tbody><tr><td><p>|a1</p></td><td><p>b</p></td></tr><tr><td><p>c</p></td><td><p>d</p></td></tr></tbody></table><p>after</p>";
    for k in ["dd", "x", "yyp", "J", "o<esc>", "O<esc>", "dG", "dgg", "d}", "D", "ccz<esc>", "3x", "VGd", "vGd", ">>", "<<", "Vjd", "dj"] {
        let (mut c, mut v) = doc(body);
        keys(&mut c, &mut v, k);
        assert!(super::super::fuzz_tests::check(&c).is_ok(), "{k}: {:?}", super::super::fuzz_tests::check(&c));
        assert!(c.doc.blocks.iter().any(|b| matches!(b.kind, BlockKind::Table(_))), "{k}: the table is still there");
        while c.undo() {}
        assert_eq!(texts(&c), ["a1", "b", "c", "d", "after"], "{k}");
    }
    // dd in a cell empties that line, the cell keeps one.
    let (mut c, mut v) = doc(body);
    keys(&mut c, &mut v, "dd");
    assert_eq!(texts(&c), ["", "b", "c", "d", "after"]);
}

#[test]
fn atomic_blocks() {
    let (mut c, mut v) = doc("<p>|a</p><hr/><p>b</p>");
    let hr = c.units()[2].id;
    c.sel = Selection::caret(Pos::new(hr, 0));
    keys(&mut c, &mut v, "x");
    assert_eq!(c.doc.blocks.len(), 2);
    keys(&mut c, &mut v, "u");
    c.sel = Selection::caret(Pos::new(hr, 0));
    keys(&mut c, &mut v, "ddp");
    assert!(matches!(c.doc.blocks[2].kind, BlockKind::Divider), "{:?}", c.doc.blocks);
    c.sel = Selection::caret(Pos::new(c.doc.blocks[2].id, 0));
    for k in ["w", "b", "e", "$", "0", "~", "r", "J", "iw", "A", "D"] {
        let mut v2 = v.clone();
        keys(&mut c, &mut v2, k);
        keys(&mut c, &mut v2, "<esc>");
        assert!(super::super::fuzz_tests::check(&c).is_ok(), "{k}");
    }
}

#[test]
fn w_skips_lines_of_blanks_and_motions_stay_on_characters() {
    let (c, _) = run(&["|<br/> <br/>第二行"], "w");
    assert_eq!(at(&c), "\n \n|第二行");
    let (c, _) = run(&["a|b<br/><br/>c"], "w");
    assert_eq!(at(&c), "ab\n|\nc", "an empty line is a word");
}

#[test]
fn cw_on_a_words_last_character_changes_only_it() {
    assert_eq!(texts(&run(&["on|e two"], "cwX<esc>").0), ["onX two"]);
    assert_eq!(texts(&run(&["on|e two three"], "c2wX<esc>").0), ["onX three"]);
    assert_eq!(texts(&run(&["|a.b"], "cWX<esc>").0), ["X"]);
}

#[test]
fn exclusive_motions_ending_at_a_line_start() {
    // `d}` from a line's start: those lines, the blank line stays.
    assert_eq!(texts(&run(&["|one", "two", "", "three"], "d}").0), ["", "three"]);
    // From inside a line: up to the end of the line before the blank one.
    assert_eq!(texts(&run(&["o|ne", "two", "", "three"], "d}").0), ["o", "", "three"]);
    // `dw` on an empty line takes the line (the heading below keeps its kind).
    let (mut c, mut v) = doc("<p>|</p><h1>Head</h1>");
    keys(&mut c, &mut v, "dw");
    assert_eq!(texts(&c), ["Head"]);
    assert!(matches!(c.doc.blocks[0].kind, BlockKind::Heading { .. }));
    // `d{` from a line's start: the blank line and the lines between.
    assert_eq!(texts(&run(&["one", "", "two", "|three"], "d{").0), ["one", "three"]);
    // `db` at a line's start: the word above up to its line's end, the line break kept (as Vim).
    assert_eq!(texts(&run(&["one two", "|three"], "db").0), ["one ", "three"]);
}

#[test]
fn find_counts_and_failures() {
    let (c, _) = run(&["|a,b,c,d"], "2t,");
    assert_eq!(at(&c), "a,|b,c,d");
    let (c, _) = run(&["a,b,c,|d"], "2T,");
    assert_eq!(at(&c), "a,b,|c,d");
    // Two `,` asked for, one there: nothing moves, nothing is deleted.
    assert_eq!(texts(&run(&["|a,b"], "d2f,").0), ["a,b"]);
    let (c, v) = run(&["|a,b"], "d2f,");
    assert_eq!(v.pending_op, None);
    let _ = c;
}

#[test]
fn visual_and_operators_stay_inside_a_table() {
    let body = "<p>before</p><table><tbody><tr><td><p>|a</p></td><td><p>b</p></td></tr></tbody></table><p>after</p>";
    let (mut c, mut v) = doc(body);
    keys(&mut c, &mut v, "vG");
    assert!(super::super::fuzz_tests::check(&c).is_ok());
    assert_eq!(c.sel.head.block, c.units()[2].id, "the selection stops at its cell's edge, as a mouse selection does");
    keys(&mut c, &mut v, "<esc>vgg");
    assert!(super::super::fuzz_tests::check(&c).is_ok());
    assert_eq!(c.sel.head.block, c.units()[2].id);
    let (mut c, mut v) = doc(body);
    keys(&mut c, &mut v, "v");
    let after = c.units()[4].id;
    c.sel.head = Pos::new(after, 0);
    v.post_vertical_move(&mut c);
    assert!(super::super::fuzz_tests::check(&c).is_ok(), "j out of the table keeps the selection in it");
    // From outside, a selection never ends in a table's cell.
    let (mut c, mut v) = doc("<p>|before</p><table><tbody><tr><td><p>a</p></td></tr></tbody></table><p>after</p>");
    keys(&mut c, &mut v, "vj");
    assert!(super::super::fuzz_tests::check(&c).is_ok());
    keys(&mut c, &mut v, "d");
    assert!(super::super::fuzz_tests::check(&c).is_ok());
}

#[test]
fn ddp_swaps_lines_and_yy_in_code_pastes_into_text() {
    let (c, _) = run(&["|one", "two", "three"], "ddp");
    assert_eq!(texts(&c), ["two", "one", "three"]);
    let (mut c, mut v) = doc(r#"<pre lang="text"><code>|x = 1
y = 2</code></pre><p>p</p>"#);
    keys(&mut c, &mut v, "yyGp");
    assert_eq!(texts(&c), ["x = 1\ny = 2", "p", "x = 1"]);
    assert!(matches!(c.block(c.units()[3].id).unwrap().kind, BlockKind::Text));
}

#[test]
fn flash_operator_is_one_undo_step() {
    let (mut c, mut v) = paras(&["|one two three"]);
    let id = c.units()[1].id;
    keys(&mut c, &mut v, "cs");
    assert!(v.flash.active);
    let rt = c.text_of(id).unwrap().clone();
    v.flash.query = "th".into();
    v.update_flash(&[(id, &rt, 0..rt.len())], c.sel.head);
    let label = v.flash.targets[0].label.chars().next().unwrap();
    v.handle_flash_key(&mut c, &VimKey::char(label));
    assert_eq!(v.mode, VimMode::Insert);
    keys(&mut c, &mut v, "X<esc>");
    assert_eq!(texts(&c), ["Xthree"]);
    assert_eq!(undo_steps(&c), 1);
}

#[test]
fn case_toggle_and_replace_on_wide_characters() {
    assert_eq!(texts(&run(&["|ßa"], "2~").0), ["SSA"]);
    assert_eq!(texts(&run(&["|a😀b"], "lrx").0), ["axb"]);
    assert_eq!(texts(&run(&["|ab"], "r😀").0), ["😀b"]);
}

#[test]
fn cc_in_a_list_keeps_the_item() {
    let (mut c, mut v) = doc("<ol><li>one</li><li>|two</li></ol>");
    keys(&mut c, &mut v, "ccX<esc>");
    assert_eq!(texts(&c), ["one", "X"]);
    assert!(matches!(c.doc.blocks[1].kind, BlockKind::Ordered { .. }));
}

#[test]
fn a_click_in_insert_begins_a_new_step() {
    let (mut c, mut v) = paras(&["|one", "two"]);
    keys(&mut c, &mut v, "iA");
    c.sel = Selection::caret(Pos::new(c.units()[2].id, 0));
    v.insert_moved(&mut c);
    keys(&mut c, &mut v, "B<esc>");
    assert_eq!(texts(&c), ["Aone", "Btwo"]);
    assert_eq!(undo_steps(&c), 2);
    // `.` puts in what was typed after the click.
    keys(&mut c, &mut v, "j.");
    let _ = &c;
}
