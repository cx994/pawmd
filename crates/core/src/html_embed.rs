//! Sandboxed HTML embed preparation: content hashing, CSS selector matching,
//! ancestor-preserving DOM isolation, external tooltip/overlay preservation,
//! strict CSP generation, and candidate extraction for visual/fallback pickers.

use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, LocalName, Namespace, QualName};
use markup5ever_rcdom::{Handle, NodeData, RcDom, SerializableHandle};
use std::collections::HashSet;
use std::fmt::Write as _;

/// Maximum raw HTML byte size accepted by preparation/inspection.
pub const MAX_HTML_BYTES: usize = crate::store::HTML_EMBED_MAX_BYTES as usize;
/// Maximum allowed DOM element nesting depth (guards against stack overflow on maliciously deep HTML).
pub const MAX_DOM_DEPTH: usize = 512;
const MAX_SELECTOR_LEN: usize = 512;
const MAX_SELECTOR_PARTS: usize = 32;

/// Result of preparing an HTML document for sandboxed rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedHtml {
    /// Final isolated, CSP-hardened HTML document.
    pub html: String,
    /// SHA-256 hex digest of the raw source HTML bytes.
    pub sha256: String,
    /// Matched element summary (tag + optional id) when a selector was used.
    pub matched_summary: Option<String>,
    /// True if the source HTML contained any `<script>` tags or inline `on*` handlers.
    pub has_scripts: bool,
}

/// Bookmark anchor resolved inside a full-page interactive HTML document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlBookmarkAnchor {
    pub selector: String,
    pub anchor_id: String,
}

/// Result of preparing a full-page interactive HTML document with bookmark anchors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedInteractiveHtml {
    pub html: String,
    pub sha256: String,
    pub has_scripts: bool,
    pub initial_anchor: Option<String>,
    pub anchors: Vec<HtmlBookmarkAnchor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareError {
    EmptySource,
    SourceTooLarge(usize),
    NestingTooDeep(usize),
    InvalidSelector(String),
    SelectorNotFound(String),
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrepareError::EmptySource => write!(f, "HTML content is empty"),
            PrepareError::SourceTooLarge(n) => write!(f, "HTML attachment exceeds size limit ({n} bytes)"),
            PrepareError::NestingTooDeep(max) => write!(f, "HTML nesting exceeds safe depth limit ({max})"),
            PrepareError::InvalidSelector(s) => write!(f, "Invalid CSS selector: {s}"),
            PrepareError::SelectorNotFound(s) => write!(f, "Selector not found in HTML: {s}"),
        }
    }
}

impl std::error::Error for PrepareError {}

/// Wrapper around `RcDom` whose `Drop` tears down the tree iteratively so
/// maliciously deep trees (e.g. 20,000 nested `<div>`s) can never stack-overflow.
struct SafeDom(RcDom);

impl Drop for SafeDom {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        stack.extend(std::mem::take(&mut *self.0.document.children.borrow_mut()));
        while let Some(node) = stack.pop() {
            node.parent.set(None);
            let kids = std::mem::take(&mut *node.children.borrow_mut());
            stack.extend(kids);
            if let NodeData::Element { template_contents, .. } = &node.data
                && let Some(tmpl) = template_contents.borrow_mut().take()
            {
                stack.push(tmpl);
            }
        }
    }
}

fn parse_html_safe(raw: &str) -> Result<SafeDom, PrepareError> {
    if raw.len() > MAX_HTML_BYTES {
        return Err(PrepareError::SourceTooLarge(raw.len()));
    }
    if raw.trim().is_empty() {
        return Err(PrepareError::EmptySource);
    }
    let dom = SafeDom(
        html5ever::parse_document(RcDom::default(), Default::default())
            .from_utf8()
            .read_from(&mut raw.as_bytes())
            .map_err(|_| PrepareError::EmptySource)?,
    );
    check_dom_depth(&dom.0.document, MAX_DOM_DEPTH)?;
    Ok(dom)
}

fn check_dom_depth(root: &Handle, max_depth: usize) -> Result<(), PrepareError> {
    let mut stack: Vec<(Handle, usize)> = vec![(root.clone(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > max_depth {
            return Err(PrepareError::NestingTooDeep(max_depth));
        }
        let next_depth = depth + usize::from(matches!(node.data, NodeData::Element { .. }));
        for c in node.children.borrow().iter() {
            stack.push((c.clone(), next_depth));
        }
    }
    Ok(())
}

/// Options controlling how embedded HTML is prepared.
#[derive(Clone, Debug, Default)]
pub struct PrepareOptions<'a> {
    pub selector: Option<&'a str>,
    pub allow_scripts: bool,
    pub presentation_fit: bool,
}

/// Candidate region extracted from an HTML document for pickers / fallback UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlCandidate {
    pub selector: String,
    pub label: String,
    pub tag: String,
    pub id: Option<String>,
    pub depth: usize,
    pub parent_selector: Option<String>,
}

/// Standard FIPS 180-4 SHA-256 hex digest (zero external dependencies in core).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        let vals = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            h[i] = h[i].wrapping_add(vals[i]);
        }
    }
    let mut out = String::with_capacity(64);
    for v in h {
        let _ = write!(out, "{v:08x}");
    }
    out
}

/// Strict Content-Security-Policy applied to both HTTP headers and `<meta>`.
pub fn csp_policy(allow_scripts: bool) -> &'static str {
    if allow_scripts {
        "default-src 'none'; style-src 'unsafe-inline' data:; img-src data: blob:; font-src data:; media-src data:; connect-src 'none'; script-src 'unsafe-inline'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'"
    } else {
        "default-src 'none'; style-src 'unsafe-inline' data:; img-src data: blob:; font-src data:; media-src data:; connect-src 'none'; script-src 'none'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'"
    }
}

/// Outer shell document hosting the sandboxed iframe.
/// NEVER combines `allow-scripts` with `allow-same-origin`.
pub fn shell_html(content_url: &str, allow_scripts: bool) -> String {
    let sandbox = if allow_scripts { "allow-scripts" } else { "" };
    let esc_url = crate::docxml::esc_attr(content_url);
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; frame-src https://pawmd-embed.invalid; style-src 'unsafe-inline'; script-src 'none'\">\
         <style>html,body{{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background:transparent;}}\
         iframe{{border:0;width:100%;height:100%;display:block;}}</style></head>\
         <body><iframe sandbox=\"{sandbox}\" referrerpolicy=\"no-referrer\" src=\"{esc_url}\"></iframe></body></html>"
    )
}

/// Prepare HTML for the visual element picker: ALL untrusted scripts, inline event
/// handlers, `<base>`, and `<meta refresh>` are removed before the trusted picker
/// overlay runs.
pub fn prepare_picker_html(raw: &str) -> Result<String, PrepareError> {
    let dom = parse_html_safe(raw)?;
    let mut has_scripts = false;
    sanitize_tree(&dom.0.document, false, &mut has_scripts);
    let csp = "default-src 'none'; style-src 'unsafe-inline' data:; img-src data: blob:; font-src data:; media-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'";
    inject_head_nodes(&dom.0.document, csp, Some(PICKER_STYLE));
    Ok(serialize_dom(&dom.0))
}

const PICKER_STYLE: &str = "\
html, body { scroll-behavior: auto !important; }\
* { cursor: crosshair !important; }\
";

/// Parse, sanitize, isolate (when `selector` is set), and serialize HTML.
pub fn prepare_html(raw: &str, opts: &PrepareOptions<'_>) -> Result<PreparedHtml, PrepareError> {
    if raw.len() > MAX_HTML_BYTES {
        return Err(PrepareError::SourceTooLarge(raw.len()));
    }
    if raw.trim().is_empty() {
        return Err(PrepareError::EmptySource);
    }
    let sha256 = sha256_hex(raw.as_bytes());
    let selector = opts.selector.map(str::trim).filter(|s| !s.is_empty());
    let parsed_sel = match selector {
        Some(s) => Some(parse_selector_list(s).ok_or_else(|| PrepareError::InvalidSelector(s.to_string()))?),
        None => None,
    };

    let dom = parse_html_safe(raw)?;

    let mut has_scripts = false;
    sanitize_tree(&dom.0.document, opts.allow_scripts, &mut has_scripts);

    let mut matched_summary = None;
    let mut extra_css = String::new();
    let mut has_figure_fit = false;

    if let (Some(raw_sel), Some(sel_list)) = (selector, parsed_sel.as_ref()) {
        let raw_parts = split_selector_list(raw_sel);
        let targets = find_targets_for_list(&dom.0.document, sel_list, &raw_parts)?;
        matched_summary = Some(summarize_targets(&targets));

        let style_text = collect_style_text(&dom.0.document);
        let overlay_hints = extract_fixed_overlay_selectors(&style_text);
        for target in &targets {
            mark_isolation_tree(target, &overlay_hints);
        }
        if targets.len() == 1 {
            has_figure_fit = mark_visual_figure_fit(&targets[0]);
        } else {
            if let Some(body) = find_tag(&dom.0.document, "body") {
                set_attr(&body, "data-paw-embed-multi", "1");
            }
            for target in &targets {
                normalize_target_svgs(target);
            }
        }
        extra_css.push_str(ISOLATION_CSS);
        if targets.len() > 1 {
            extra_css.push_str(MULTI_TARGET_CSS);
        }
    } else {
        extra_css.push_str(FULL_PAGE_CSS);
        if let Some(body) = find_tag(&dom.0.document, "body") {
            let visible_kids: Vec<Handle> = element_children(&body)
                .into_iter()
                .filter(|c| !matches!(tag_name(c).as_deref(), Some("script" | "style" | "link" | "template" | "noscript")))
                .collect();
            if visible_kids.len() == 1 && mark_visual_figure_fit(&visible_kids[0]) {
                set_attr(&visible_kids[0], "data-paw-embed-target", "1");
                has_figure_fit = true;
            }
        }
    }

    if has_figure_fit {
        extra_css.push_str(FIGURE_FIT_CSS);
    }

    if opts.presentation_fit {
        extra_css.push_str(if selector.is_some() { PRESENTATION_TARGET_CSS } else { PRESENTATION_FULL_CSS });
    }

    inject_head_nodes(&dom.0.document, csp_policy(opts.allow_scripts), Some(&extra_css));
    let html = serialize_dom(&dom.0);
    Ok(PreparedHtml { html, sha256, matched_summary, has_scripts })
}

/// Prepare the FULL HTML document for sandboxed interactive viewing (never hides
/// sibling sections with `ISOLATION_CSS`), injecting non-destructive DOM anchors
/// so sidebar bookmarks jump via native URL fragments even with scripts disabled.
pub fn prepare_interactive_html(
    raw: &str,
    bookmark_selectors: &[&str],
    initial_selector: Option<&str>,
    allow_scripts: bool,
    presentation_fit: bool,
) -> Result<PreparedInteractiveHtml, PrepareError> {
    if raw.len() > MAX_HTML_BYTES {
        return Err(PrepareError::SourceTooLarge(raw.len()));
    }
    if raw.trim().is_empty() {
        return Err(PrepareError::EmptySource);
    }
    let sha256 = sha256_hex(raw.as_bytes());
    let dom = parse_html_safe(raw)?;

    let mut has_scripts = false;
    sanitize_tree(&dom.0.document, allow_scripts, &mut has_scripts);

    let mut id_counts = std::collections::HashMap::<String, usize>::new();
    count_ids(&dom.0.document, &mut id_counts);
    let mut used_ids: HashSet<String> = id_counts.keys().cloned().collect();
    let mut next_synth = 0usize;

    let mut ordered_selectors: Vec<String> = Vec::new();
    let mut seen_sel: HashSet<String> = HashSet::new();
    let initial_clean = initial_selector.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(sel) = &initial_clean
        && seen_sel.insert(sel.clone())
    {
        ordered_selectors.push(sel.clone());
    }
    for raw_sel in bookmark_selectors {
        let s = raw_sel.trim();
        if !s.is_empty() && seen_sel.insert(s.to_string()) {
            ordered_selectors.push(s.to_string());
        }
    }

    let mut anchors = Vec::new();
    let mut initial_anchor = None;
    for sel_str in ordered_selectors {
        let Some(parsed) = parse_selector_list(&sel_str) else { continue };
        let Some(target) = find_first_match(&dom.0.document, &parsed) else { continue };
        let anchor_id = match get_attr(&target, "id").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(existing) => existing,
            None => {
                loop {
                    let cand = format!("paw-bm-{next_synth}");
                    next_synth += 1;
                    if used_ids.insert(cand.clone()) {
                        set_attr(&target, "id", &cand);
                        break cand;
                    }
                }
            }
        };
        set_attr(&target, "data-paw-bm", "1");
        if initial_clean.as_deref() == Some(sel_str.as_str()) {
            initial_anchor = Some(anchor_id.clone());
        }
        anchors.push(HtmlBookmarkAnchor { selector: sel_str, anchor_id });
    }

    let mut extra_css = String::from(FULL_PAGE_CSS);
    extra_css.push_str(INTERACTIVE_BOOKMARK_CSS);
    if presentation_fit {
        extra_css.push_str(PRESENTATION_FULL_CSS);
    }

    inject_head_nodes(&dom.0.document, csp_policy(allow_scripts), Some(&extra_css));
    let html = serialize_dom(&dom.0);
    Ok(PreparedInteractiveHtml { html, sha256, has_scripts, initial_anchor, anchors })
}

/// Inspect raw HTML and return whether it contains scripts, its SHA-256 hash,
/// and whether `selector` (if any) currently matches a node.
pub fn inspect_html(raw: &str, selector: Option<&str>) -> Result<(String, bool, Option<String>), PrepareError> {
    if raw.len() > MAX_HTML_BYTES {
        return Err(PrepareError::SourceTooLarge(raw.len()));
    }
    if raw.trim().is_empty() {
        return Err(PrepareError::EmptySource);
    }
    let sha256 = sha256_hex(raw.as_bytes());
    let dom = parse_html_safe(raw)?;
    let has_scripts = tree_has_scripts(&dom.0.document);
    let matched = match_selector_in_dom(&dom.0.document, selector)?;
    Ok((sha256, has_scripts, matched))
}

/// Validate a CSS selector against raw HTML without recomputing SHA-256.
pub fn check_selector(raw: &str, selector: Option<&str>) -> Result<Option<String>, PrepareError> {
    let dom = parse_html_safe(raw)?;
    match_selector_in_dom(&dom.0.document, selector)
}

/// Split a comma-separated CSS selector list at top-level commas (respecting quotes/brackets/parens).
pub fn split_selector_list(input: &str) -> Vec<String> {
    split_top_level(input, ',')
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn match_selector_in_dom(doc: &Handle, selector: Option<&str>) -> Result<Option<String>, PrepareError> {
    match selector.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let sel = parse_selector_list(s).ok_or_else(|| PrepareError::InvalidSelector(s.to_string()))?;
            let raw_parts = split_selector_list(s);
            let targets = find_targets_for_list(doc, &sel, &raw_parts)?;
            Ok(Some(summarize_targets(&targets)))
        }
        None => Ok(None),
    }
}

fn summarize_targets(targets: &[Handle]) -> String {
    let first = &targets[0];
    let t = tag_name(first).unwrap_or_default();
    let head = match get_attr(first, "id").filter(|id| !id.is_empty()) {
        Some(id) => format!("{t}#{id}"),
        None => t,
    };
    if targets.len() > 1 {
        format!("{head} (+{} more)", targets.len() - 1)
    } else {
        head
    }
}

fn is_strict_descendant(node: &Handle, ancestor: &Handle) -> bool {
    let mut cur = parent_of(node);
    while let Some(p) = cur {
        if std::rc::Rc::ptr_eq(&p, ancestor) {
            return true;
        }
        cur = parent_of(&p);
    }
    false
}

fn find_targets_for_list(root: &Handle, sels: &[ComplexSelector], raw_parts: &[String]) -> Result<Vec<Handle>, PrepareError> {
    let mut matched = Vec::with_capacity(sels.len());
    for (idx, sel) in sels.iter().enumerate() {
        let Some(node) = find_first_match(root, std::slice::from_ref(sel)) else {
            let label = raw_parts.get(idx).cloned().unwrap_or_default();
            return Err(PrepareError::SelectorNotFound(label));
        };
        if !matched.iter().any(|m| std::rc::Rc::ptr_eq(m, &node)) {
            matched.push(node);
        }
    }
    if matched.len() <= 1 {
        return Ok(matched);
    }
    // Drop redundant targets already contained inside another selected target so
    // ancestor isolation never hides sibling children inside the outer target.
    let kept: Vec<Handle> = matched
        .iter()
        .enumerate()
        .filter(|(i, node)| {
            !matched
                .iter()
                .enumerate()
                .any(|(j, other)| *i != j && is_strict_descendant(node, other))
        })
        .map(|(_, node)| node.clone())
        .collect();
    Ok(kept)
}

fn normalize_target_svgs(root: &Handle) {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if tag_name(&node).as_deref() == Some("svg") {
            if !is_tiny_icon_graphic(&node) {
                normalize_svg_for_fit(&node);
            }
            continue;
        }
        for c in node.children.borrow().iter().rev() {
            stack.push(c.clone());
        }
    }
}

/// Extract semantic candidate regions (`figure`, `section`, `table`, `svg`, `article`,
/// `main`, `canvas`, and elements with an `id`) for fallback / quick-select UI.
pub fn extract_candidates(raw: &str) -> Vec<HtmlCandidate> {
    let Ok(dom) = parse_html_safe(raw) else {
        return vec![];
    };
    let mut id_counts = std::collections::HashMap::<String, usize>::new();
    count_ids(&dom.0.document, &mut id_counts);
    let mut out = vec![];
    let root = find_tag(&dom.0.document, "body").unwrap_or_else(|| dom.0.document.clone());
    collect_candidates(&root, &id_counts, &mut out);
    out
}

const ISOLATION_CSS: &str = "\
html, body {\
  margin: 0 !important;\
  padding: 0 !important;\
  min-height: 0 !important;\
  height: auto !important;\
  width: 100% !important;\
  max-width: none !important;\
  overflow-x: auto !important;\
}\
body { padding: 12px 18px !important; box-sizing: border-box !important; }\
[data-paw-embed-ancestor]:not(body) {\
  display: block !important;\
  margin: 0 !important;\
  padding: 0 !important;\
  width: 100% !important;\
  max-width: none !important;\
  min-width: 0 !important;\
  min-height: 0 !important;\
  height: auto !important;\
  border: none !important;\
  box-shadow: none !important;\
  outline: none !important;\
  position: static !important;\
  transform: none !important;\
  float: none !important;\
  overflow: visible !important;\
  gap: 0 !important;\
  grid-template-columns: none !important;\
}\
[data-paw-embed-ancestor] > :not([data-paw-embed-ancestor]):not([data-paw-embed-target]):not([data-paw-embed-overlay]):not(style):not(script):not(link):not(template) {\
  display: none !important;\
}\
[data-paw-embed-target] {\
  margin: 0 auto !important;\
  max-width: 100% !important;\
  box-sizing: border-box !important;\
}\
";

const MULTI_TARGET_CSS: &str = "\
body[data-paw-embed-multi=\"1\"] [data-paw-embed-target] {\
  margin: 0 auto 16px auto !important;\
  max-width: 100% !important;\
  box-sizing: border-box !important;\
}\
body[data-paw-embed-multi=\"1\"] [data-paw-embed-target] svg,\
body[data-paw-embed-multi=\"1\"] [data-paw-embed-target] img,\
body[data-paw-embed-multi=\"1\"] [data-paw-embed-target] canvas {\
  max-width: 100% !important;\
}\
";

const FIGURE_FIT_CSS: &str = "\
html:has([data-paw-embed-fit=\"figure\"]),\
body:has([data-paw-embed-fit=\"figure\"]) {\
  height: 100vh !important;\
  max-height: 100vh !important;\
  overflow: hidden !important;\
  display: flex !important;\
  flex-direction: column !important;\
  align-items: center !important;\
  justify-content: center !important;\
  box-sizing: border-box !important;\
}\
body:has([data-paw-embed-fit=\"figure\"]) {\
  padding: 12px 18px !important;\
}\
[data-paw-embed-ancestor]:not(body):has([data-paw-embed-fit=\"figure\"]) {\
  display: flex !important;\
  flex-direction: column !important;\
  align-items: center !important;\
  justify-content: center !important;\
  flex: 1 1 0% !important;\
  width: 100% !important;\
  height: 100% !important;\
  min-height: 0 !important;\
  overflow: hidden !important;\
}\
[data-paw-embed-target][data-paw-embed-fit=\"figure\"] {\
  display: flex !important;\
  flex-direction: column !important;\
  align-items: center !important;\
  justify-content: center !important;\
  flex: 1 1 0% !important;\
  width: 100% !important;\
  max-width: 100% !important;\
  height: 100% !important;\
  max-height: 100% !important;\
  min-height: 0 !important;\
  margin: 0 auto !important;\
  overflow: hidden !important;\
  box-sizing: border-box !important;\
}\
[data-paw-embed-target][data-paw-embed-fit=\"figure\"] > :not([data-paw-embed-stage]):not([data-paw-embed-graphic]) {\
  flex: 0 0 auto !important;\
  max-width: 100% !important;\
  box-sizing: border-box !important;\
}\
[data-paw-embed-fit=\"figure\"] [data-paw-embed-stage=\"1\"] {\
  flex: 1 1 0% !important;\
  min-height: 0 !important;\
  min-width: 0 !important;\
  width: 100% !important;\
  max-width: 100% !important;\
  display: flex !important;\
  align-items: center !important;\
  justify-content: center !important;\
  overflow: hidden !important;\
  box-sizing: border-box !important;\
}\
[data-paw-embed-fit=\"figure\"] [data-paw-embed-graphic=\"1\"],\
[data-paw-embed-target][data-paw-embed-fit=\"figure\"][data-paw-embed-graphic=\"1\"] {\
  display: block !important;\
  flex: 1 1 0% !important;\
  min-height: 0 !important;\
  min-width: 0 !important;\
  width: 100% !important;\
  height: 100% !important;\
  max-width: 100% !important;\
  max-height: 100% !important;\
  object-fit: contain !important;\
  margin: 0 auto !important;\
}\
html:has([data-paw-embed-fit=\"figure-multi\"]),\
body:has([data-paw-embed-fit=\"figure-multi\"]) {\
  min-height: 100vh !important;\
  overflow: auto !important;\
  box-sizing: border-box !important;\
}\
[data-paw-embed-fit=\"figure-multi\"] [data-paw-embed-graphic=\"1\"] {\
  display: block !important;\
  max-width: 100% !important;\
  max-height: calc(100vh - 120px) !important;\
  height: auto !important;\
  margin: 0 auto !important;\
}\
";

const FULL_PAGE_CSS: &str = "\
html, body { max-width: 100%; overflow-x: auto; }\
";

const INTERACTIVE_BOOKMARK_CSS: &str = "\
[data-paw-bm] { scroll-margin-top: 18px; }\
[data-paw-bm]:target {\
  outline: 2px solid #d97757 !important;\
  outline-offset: 4px !important;\
  border-radius: 4px;\
}\
";

const PRESENTATION_TARGET_CSS: &str = "\
html:not(:has([data-paw-embed-fit=\"figure\"])),\
body:not(:has([data-paw-embed-fit=\"figure\"])) {\
  height: 100vh !important;\
  max-height: 100vh !important;\
  overflow: auto !important;\
  box-sizing: border-box !important;\
}\
[data-paw-embed-target]:not([data-paw-embed-fit=\"figure\"]) {\
  max-width: 100% !important;\
}\
[data-paw-embed-target]:not([data-paw-embed-fit=\"figure\"]) table {\
  max-width: 100%;\
}\
";

const PRESENTATION_FULL_CSS: &str = "\
html:not(:has([data-paw-embed-fit=\"figure\"])),\
body:not(:has([data-paw-embed-fit=\"figure\"])) {\
  height: 100vh !important;\
  overflow: auto !important;\
  box-sizing: border-box !important;\
}\
";

// ---- DOM Helpers ----

fn tag_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string().to_ascii_lowercase()),
        _ => None,
    }
}

fn get_attr(node: &Handle, key: &str) -> Option<String> {
    match &node.data {
        NodeData::Element { attrs, .. } => attrs
            .borrow()
            .iter()
            .find(|a| a.name.local.as_ref().eq_ignore_ascii_case(key))
            .map(|a| a.value.to_string()),
        _ => None,
    }
}

fn set_attr(node: &Handle, key: &str, val: &str) {
    if let NodeData::Element { attrs, .. } = &node.data {
        let mut list = attrs.borrow_mut();
        if let Some(a) = list.iter_mut().find(|a| a.name.local.as_ref().eq_ignore_ascii_case(key)) {
            a.value = StrTendril::from(val);
        } else {
            list.push(Attribute {
                name: QualName::new(None, Namespace::from(""), LocalName::from(key)),
                value: StrTendril::from(val),
            });
        }
    }
}

fn parent_of(node: &Handle) -> Option<Handle> {
    let weak = node.parent.take();
    let parent = weak.as_ref().and_then(|w| w.upgrade());
    node.parent.set(weak);
    parent
}

fn find_tag(root: &Handle, target: &str) -> Option<Handle> {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if tag_name(&node).as_deref() == Some(target) {
            return Some(node);
        }
        let kids = node.children.borrow();
        for c in kids.iter().rev() {
            stack.push(c.clone());
        }
    }
    None
}

fn element_children(node: &Handle) -> Vec<Handle> {
    node.children
        .borrow()
        .iter()
        .filter(|c| matches!(c.data, NodeData::Element { .. }))
        .cloned()
        .collect()
}

fn text_content(root: &Handle, out: &mut String, limit: usize) {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        match &node.data {
            NodeData::Text { contents } => {
                let s = contents.borrow();
                let t = s.trim();
                if !t.is_empty() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    for ch in t.chars() {
                        if out.len() >= limit {
                            break;
                        }
                        out.push(ch);
                    }
                }
            }
            NodeData::Element { .. } => {
                if matches!(tag_name(&node).as_deref(), Some("style" | "script" | "svg")) {
                    continue;
                }
                let kids = node.children.borrow();
                for c in kids.iter().rev() {
                    stack.push(c.clone());
                }
            }
            _ => {}
        }
    }
}

fn tree_has_scripts(root: &Handle) -> bool {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            if name.local.as_ref().eq_ignore_ascii_case("script") {
                return true;
            }
            for a in attrs.borrow().iter() {
                let k = a.name.local.as_ref().to_ascii_lowercase();
                if k.starts_with("on") && k.len() > 2 {
                    return true;
                }
                if matches!(k.as_str(), "href" | "src" | "xlink:href" | "formaction" | "action") && is_js_uri(&a.value) {
                    return true;
                }
            }
        }
        let kids = node.children.borrow();
        for c in kids.iter().rev() {
            stack.push(c.clone());
        }
    }
    false
}

fn is_js_uri(v: &str) -> bool {
    let cleaned: String = v.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect();
    let lower = cleaned.to_ascii_lowercase();
    lower.starts_with("javascript:") || lower.starts_with("vbscript:")
}

fn sanitize_tree(root: &Handle, allow_scripts: bool, has_scripts: &mut bool) {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        // Strip dangerous child elements first.
        {
            let mut kids = node.children.borrow_mut();
            kids.retain(|c| {
                let Some(t) = tag_name(c) else { return true };
                match t.as_str() {
                    "script" => {
                        *has_scripts = true;
                        allow_scripts
                    }
                    "base" => false,
                    "meta" => {
                        let equiv = get_attr(c, "http-equiv").unwrap_or_default().trim().to_ascii_lowercase();
                        !matches!(equiv.as_str(), "content-security-policy" | "refresh")
                    }
                    "iframe" | "object" | "embed" | "applet" => false,
                    _ => true,
                }
            });
        }
        // Strip unsafe attributes on current element.
        if let NodeData::Element { attrs, .. } = &node.data {
            let mut list = attrs.borrow_mut();
            list.retain(|a| {
                let k = a.name.local.as_ref().to_ascii_lowercase();
                if k.starts_with("on") && k.len() > 2 {
                    *has_scripts = true;
                    return allow_scripts;
                }
                if matches!(k.as_str(), "href" | "src" | "xlink:href" | "formaction" | "action") && is_js_uri(&a.value) {
                    *has_scripts = true;
                    return false;
                }
                true
            });
        }
        let kids = node.children.borrow();
        for c in kids.iter().rev() {
            stack.push(c.clone());
        }
    }
}

fn collect_style_text(root: &Handle) -> String {
    let mut out = String::new();
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if tag_name(&node).as_deref() == Some("style") {
            for c in node.children.borrow().iter() {
                if let NodeData::Text { contents } = &c.data {
                    out.push_str(&contents.borrow());
                    out.push('\n');
                }
            }
            continue;
        }
        let kids = node.children.borrow();
        for c in kids.iter().rev() {
            stack.push(c.clone());
        }
    }
    out
}

fn parse_positive_px(v: Option<String>) -> Option<f32> {
    let s = v?.trim().to_ascii_lowercase();
    if s.is_empty() || s.ends_with('%') {
        return None;
    }
    let num = s.strip_suffix("px").unwrap_or(&s).trim();
    num.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.)
}

fn is_tiny_icon_graphic(node: &Handle) -> bool {
    let w = parse_positive_px(get_attr(node, "width"));
    let h = parse_positive_px(get_attr(node, "height"));
    if let (Some(w), Some(h)) = (w, h) && w <= 36. && h <= 36. {
        return true;
    }
    if let Some(vb) = get_attr(node, "viewBox") {
        let nums: Vec<f32> = vb.split(|c: char| c.is_whitespace() || c == ',').filter_map(|p| p.parse().ok()).collect();
        if nums.len() == 4 && nums[2] <= 36. && nums[3] <= 36. && w.is_none_or(|x| x <= 36.) && h.is_none_or(|y| y <= 36.) {
            return true;
        }
    }
    false
}

/// Detect whether `target` is a standalone visual figure/chart/SVG/canvas/image
/// (rather than a scrollable table or long article). When true, marks the target,
/// graphic(s), and intermediate stage wrapper so pure CSS fits the entire figure
/// — including axes, legends, and caption — centered inside the viewport.
fn mark_visual_figure_fit(target: &Handle) -> bool {
    let t_tag = tag_name(target).unwrap_or_default();
    if matches!(t_tag.as_str(), "svg" | "img" | "canvas" | "picture") {
        normalize_svg_for_fit(target);
        set_attr(target, "data-paw-embed-graphic", "1");
        set_attr(target, "data-paw-embed-fit", "figure");
        return true;
    }

    let mut graphics: Vec<Handle> = vec![];
    let mut has_data_table = false;
    let mut text_chars = 0usize;
    let mut stack: Vec<(Handle, bool)> = vec![(target.clone(), false)];
    while let Some((node, in_button)) = stack.pop() {
        match &node.data {
            NodeData::Text { contents } => {
                text_chars += contents.borrow().trim().chars().count();
            }
            NodeData::Element { .. } => {
                let tag = tag_name(&node).unwrap_or_default();
                if matches!(tag.as_str(), "style" | "script" | "template" | "noscript") {
                    continue;
                }
                if tag == "table" {
                    has_data_table = true;
                    continue;
                }
                let next_btn = in_button || matches!(tag.as_str(), "button" | "summary");
                if matches!(tag.as_str(), "svg" | "img" | "canvas") {
                    if !in_button && !is_tiny_icon_graphic(&node) {
                        graphics.push(node.clone());
                    }
                    continue;
                }
                let kids = node.children.borrow();
                for c in kids.iter().rev() {
                    stack.push((c.clone(), next_btn));
                }
            }
            _ => {}
        }
    }

    if has_data_table || graphics.is_empty() || text_chars > 1800 {
        return false;
    }

    for g in &graphics {
        normalize_svg_for_fit(g);
        set_attr(g, "data-paw-embed-graphic", "1");
    }

    if graphics.len() == 1 {
        let mut cur = parent_of(&graphics[0]);
        while let Some(p) = cur {
            if std::rc::Rc::ptr_eq(&p, target) {
                break;
            }
            set_attr(&p, "data-paw-embed-stage", "1");
            cur = parent_of(&p);
        }
        set_attr(target, "data-paw-embed-fit", "figure");
    } else {
        set_attr(target, "data-paw-embed-fit", "figure-multi");
    }
    true
}

fn normalize_svg_for_fit(node: &Handle) {
    if tag_name(node).as_deref() != Some("svg") {
        return;
    }
    if get_attr(node, "viewBox").is_none()
        && let (Some(w), Some(h)) = (parse_positive_px(get_attr(node, "width")), parse_positive_px(get_attr(node, "height")))
    {
        set_attr(node, "viewBox", &format!("0 0 {w} {h}"));
    }
    let par = get_attr(node, "preserveAspectRatio").unwrap_or_default();
    if par.is_empty() || par.eq_ignore_ascii_case("none") {
        set_attr(node, "preserveAspectRatio", "xMidYMid meet");
    }
}

/// Find `#id` or `.class` tokens defined with `position: fixed` and (`pointer-events: none`
/// or `opacity: 0` or `visibility: hidden` or `display: none`) in `<style>` blocks, so
/// external chart tooltips/overlays stay alive when isolating a chart.
fn extract_fixed_overlay_selectors(css: &str) -> (HashSet<String>, HashSet<String>) {
    let mut ids = HashSet::new();
    let mut classes = HashSet::new();
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let sel_part = &rest[..open];
        rest = &rest[open + 1..];
        let Some(close) = rest.find('}') else { break };
        let body = &rest[..close];
        rest = &rest[close + 1..];
        let b = body.to_ascii_lowercase();
        let is_fixed_or_abs = b.contains("position:fixed") || b.contains("position: fixed")
            || b.contains("position:absolute") || b.contains("position: absolute");
        let is_overlay_like = b.contains("pointer-events:none") || b.contains("pointer-events: none")
            || b.contains("opacity:0") || b.contains("opacity: 0")
            || b.contains("visibility:hidden") || b.contains("visibility: hidden")
            || b.contains("display:none") || b.contains("display: none");
        if is_fixed_or_abs && is_overlay_like {
            for piece in sel_part.split(',') {
                let p = piece.trim();
                if let Some(id) = p.strip_prefix('#') && !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    ids.insert(id.to_string());
                } else if let Some(cl) = p.strip_prefix('.') && !cl.is_empty() && cl.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    classes.insert(cl.to_string());
                }
            }
        }
    }
    (ids, classes)
}

fn is_preserved_overlay(node: &Handle, hints: &(HashSet<String>, HashSet<String>)) -> bool {
    let Some(t) = tag_name(node) else { return false };
    if matches!(t.as_str(), "style" | "script" | "link" | "template") {
        return true;
    }
    // Preserve hidden SVG <defs> / <symbol> sprite blocks referenced via `url(#...)`.
    if t == "svg" {
        let has_defs = node.children.borrow().iter().any(|c| {
            matches!(tag_name(c).as_deref(), Some("defs" | "symbol" | "lineargradient" | "radialgradient" | "clippath" | "mask" | "filter" | "marker"))
        });
        if has_defs {
            let mut txt = String::new();
            text_content(node, &mut txt, 8);
            if txt.is_empty() {
                return true;
            }
        }
    }
    // Semantic tooltip/status/live regions (e.g. role="status", role="tooltip", aria-live).
    if let Some(role) = get_attr(node, "role") {
        let r = role.trim().to_ascii_lowercase();
        if matches!(r.as_str(), "tooltip" | "status" | "alert" | "dialog") {
            return true;
        }
    }
    if get_attr(node, "aria-live").is_some() {
        return true;
    }
    // CSS-detected fixed/absolute hidden/non-pointer overlays.
    if let Some(id) = get_attr(node, "id") && hints.0.contains(id.trim()) {
        return true;
    }
    if let Some(cls) = get_attr(node, "class") && cls.split_whitespace().any(|c| hints.1.contains(c)) {
        return true;
    }
    // Inline style position:fixed with opacity:0 / display:none / pointer-events:none.
    if let Some(st) = get_attr(node, "style") {
        let s = st.to_ascii_lowercase();
        if (s.contains("position:fixed") || s.contains("position: fixed"))
            && (s.contains("pointer-events:none") || s.contains("pointer-events: none") || s.contains("opacity:0") || s.contains("opacity: 0") || s.contains("display:none") || s.contains("display: none"))
        {
            return true;
        }
    }
    false
}

fn mark_isolation_tree(target: &Handle, overlay_hints: &(HashSet<String>, HashSet<String>)) {
    set_attr(target, "data-paw-embed-target", "1");
    let mut cur = target.clone();
    while let Some(parent) = parent_of(&cur) {
        let Some(pt) = tag_name(&parent) else { break };
        if pt == "html" {
            break;
        }
        set_attr(&parent, "data-paw-embed-ancestor", "1");
        // Mark any sibling overlay/tooltip nodes under this ancestor so they stay visible when triggered.
        let kids: Vec<Handle> = parent.children.borrow().clone();
        for k in kids {
            if !std::rc::Rc::ptr_eq(&k, &cur) && is_preserved_overlay(&k, overlay_hints) {
                set_attr(&k, "data-paw-embed-overlay", "1");
            }
        }
        if pt == "body" {
            break;
        }
        cur = parent;
    }
}

fn make_element(tag: &str, attrs: Vec<(&str, &str)>, text: Option<&str>) -> Handle {
    let el = markup5ever_rcdom::Node::new(NodeData::Element {
        name: QualName::new(None, Namespace::from("http://www.w3.org/1999/xhtml"), LocalName::from(tag)),
        attrs: std::cell::RefCell::new(
            attrs
                .into_iter()
                .map(|(k, v)| Attribute {
                    name: QualName::new(None, Namespace::from(""), LocalName::from(k)),
                    value: StrTendril::from(v),
                })
                .collect(),
        ),
        template_contents: std::cell::RefCell::new(None),
        mathml_annotation_xml_integration_point: false,
    });
    if let Some(t) = text {
        let txt = markup5ever_rcdom::Node::new(NodeData::Text {
            contents: std::cell::RefCell::new(StrTendril::from(t)),
        });
        txt.parent.set(Some(std::rc::Rc::downgrade(&el)));
        el.children.borrow_mut().push(txt);
    }
    el
}

fn inject_head_nodes(doc: &Handle, csp: &str, style_css: Option<&str>) {
    let head = find_tag(doc, "head").or_else(|| {
        let html = find_tag(doc, "html")?;
        let h = make_element("head", vec![], None);
        h.parent.set(Some(std::rc::Rc::downgrade(&html)));
        html.children.borrow_mut().insert(0, h.clone());
        Some(h)
    });
    let Some(head) = head else { return };
    let meta = make_element("meta", vec![("http-equiv", "Content-Security-Policy"), ("content", csp)], None);
    meta.parent.set(Some(std::rc::Rc::downgrade(&head)));
    head.children.borrow_mut().insert(0, meta);
    if let Some(css) = style_css {
        let style = make_element("style", vec![("data-paw-embed-style", "1")], Some(css));
        style.parent.set(Some(std::rc::Rc::downgrade(&head)));
        head.children.borrow_mut().push(style);
    }
}

fn serialize_dom(dom: &RcDom) -> String {
    let mut bytes = Vec::new();
    let ser: SerializableHandle = dom.document.clone().into();
    let _ = html5ever::serialize(&mut bytes, &ser, html5ever::serialize::SerializeOpts::default());
    String::from_utf8(bytes).unwrap_or_default()
}

// ---- Candidate Extraction & Stable Selector Generation ----

fn count_ids(root: &Handle, counts: &mut std::collections::HashMap<String, usize>) {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if let Some(id) = get_attr(&node, "id").filter(|s| !s.trim().is_empty()) {
            *counts.entry(id.trim().to_string()).or_insert(0) += 1;
        }
        let kids = node.children.borrow();
        for c in kids.iter().rev() {
            stack.push(c.clone());
        }
    }
}

fn css_escape_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, ch) in s.chars().enumerate() {
        if (i == 0 && ch.is_ascii_digit()) || !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn build_selector(node: &Handle, id_counts: &std::collections::HashMap<String, usize>) -> String {
    let mut parts = vec![];
    let mut cur = Some(node.clone());
    while let Some(n) = cur {
        let Some(t) = tag_name(&n) else { break };
        if matches!(t.as_str(), "html" | "body") {
            if parts.is_empty() {
                parts.push(t);
            }
            break;
        }
        if let Some(id) = get_attr(&n, "id").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            && id_counts.get(&id).copied().unwrap_or(0) == 1
        {
            parts.push(format!("#{}", css_escape_ident(&id)));
            break;
        }
        let mut seg = t.clone();
        if let Some(parent) = parent_of(&n) {
            let siblings: Vec<Handle> = element_children(&parent)
                .into_iter()
                .filter(|s| tag_name(s).as_deref() == Some(t.as_str()))
                .collect();
            if siblings.len() > 1
                && let Some(pos) = siblings.iter().position(|s| std::rc::Rc::ptr_eq(s, &n))
            {
                let _ = write!(seg, ":nth-of-type({})", pos + 1);
            }
        }
        parts.push(seg);
        cur = parent_of(&n);
    }
    parts.reverse();
    parts.join(" > ")
}

fn collect_candidates(
    root: &Handle,
    id_counts: &std::collections::HashMap<String, usize>,
    out: &mut Vec<HtmlCandidate>,
) {
    let mut stack: Vec<(Handle, usize, Option<String>)> = vec![(root.clone(), 0, None)];
    while let Some((node, depth, parent_sel)) = stack.pop() {
        if out.len() >= 120 {
            break;
        }
        let Some(t) = tag_name(&node) else { continue };
        if matches!(t.as_str(), "script" | "style" | "head" | "meta" | "link" | "noscript") {
            continue;
        }
        let id = get_attr(&node, "id").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let interesting = t != "body"
            && (id.is_some()
                || matches!(
                    t.as_str(),
                    "figure" | "section" | "article" | "table" | "svg" | "main" | "canvas" | "h1" | "h2" | "h3"
                ));
        let mut next_parent = parent_sel.clone();
        if interesting {
            let selector = build_selector(&node, id_counts);
            let mut snippet = String::new();
            text_content(&node, &mut snippet, 48);
            let label = match (&id, snippet.is_empty()) {
                (Some(id), false) => format!("#{id} — {snippet}"),
                (Some(id), true) => format!("#{id} ({t})"),
                (None, false) => format!("<{t}> {snippet}"),
                (None, true) => format!("<{t}>"),
            };
            out.push(HtmlCandidate {
                selector: selector.clone(),
                label,
                tag: t.clone(),
                id,
                depth,
                parent_selector: parent_sel,
            });
            next_parent = Some(selector);
        }
        if matches!(t.as_str(), "svg") {
            continue;
        }
        let next_depth = depth + usize::from(interesting);
        for c in element_children(&node).into_iter().rev() {
            stack.push((c, next_depth, next_parent.clone()));
        }
    }
}

// ---- CSS Selector Parser & Matcher ----

#[derive(Clone, Debug)]
enum AttrOp {
    Exists,
    Equals(String),
    Prefix(String),
    Suffix(String),
    Contains(String),
    Word(String),
}

#[derive(Clone, Debug)]
enum Pseudo {
    NthChild(usize),
    NthOfType(usize),
    FirstChild,
    LastChild,
    FirstOfType,
    LastOfType,
}

#[derive(Clone, Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, AttrOp)>,
    pseudos: Vec<Pseudo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

#[derive(Clone, Debug)]
struct ComplexSelector {
    /// Stored left-to-right: `parts[0] (comb[0]) parts[1] ...`
    first: Compound,
    rest: Vec<(Combinator, Compound)>,
}

fn parse_selector_list(input: &str) -> Option<Vec<ComplexSelector>> {
    if input.len() > MAX_SELECTOR_LEN {
        return None;
    }
    let mut out = vec![];
    for part in split_top_level(input, ',') {
        let p = part.trim();
        if p.is_empty() {
            return None;
        }
        out.push(parse_complex(p)?);
        if out.len() > MAX_SELECTOR_PARTS {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0;
    let mut quote: Option<char> = None;
    let mut bracket = 0usize;
    let mut paren = 0usize;
    let mut esc = false;
    for (i, ch) in s.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' {
            esc = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            c if c == sep && bracket == 0 && paren == 0 => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

struct Cursor<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(s: &'a str) -> Self { Self { s, pos: 0 } }
    fn rest(&self) -> &'a str { &self.s[self.pos..] }
    fn peek(&self) -> Option<char> { self.rest().chars().next() }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }
    fn skip_ws(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(char::is_whitespace) {
            self.next();
        }
        self.pos > start
    }
    fn read_ident(&mut self) -> Option<String> {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.next();
                if let Some(e) = self.next() {
                    out.push(e);
                }
            } else if c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii() {
                out.push(c);
                self.next();
            } else {
                break;
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

fn parse_complex(s: &str) -> Option<ComplexSelector> {
    let mut cur = Cursor::new(s);
    cur.skip_ws();
    let first = parse_compound(&mut cur)?;
    let mut rest = vec![];
    loop {
        let had_ws = cur.skip_ws();
        let Some(c) = cur.peek() else { break };
        let comb = match c {
            '>' => { cur.next(); cur.skip_ws(); Combinator::Child }
            '+' => { cur.next(); cur.skip_ws(); Combinator::AdjacentSibling }
            '~' => { cur.next(); cur.skip_ws(); Combinator::GeneralSibling }
            _ if had_ws => Combinator::Descendant,
            _ => return None,
        };
        let next_comp = parse_compound(&mut cur)?;
        rest.push((comb, next_comp));
        if rest.len() >= MAX_SELECTOR_PARTS {
            return None;
        }
    }
    Some(ComplexSelector { first, rest })
}

fn parse_compound(cur: &mut Cursor<'_>) -> Option<Compound> {
    let mut comp = Compound::default();
    let mut any = false;
    if cur.peek() == Some('*') {
        cur.next();
        any = true;
    } else if cur.peek().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
        comp.tag = Some(cur.read_ident()?.to_ascii_lowercase());
        any = true;
    }
    while let Some(c) = cur.peek() {
        match c {
            '#' => {
                cur.next();
                comp.id = Some(cur.read_ident()?);
                any = true;
            }
            '.' => {
                cur.next();
                comp.classes.push(cur.read_ident()?);
                any = true;
            }
            '[' => {
                cur.next();
                cur.skip_ws();
                let name = cur.read_ident()?.to_ascii_lowercase();
                cur.skip_ws();
                let op = if cur.peek() == Some(']') {
                    cur.next();
                    AttrOp::Exists
                } else {
                    let kind = match cur.next()? {
                        '=' => '=',
                        k @ ('^' | '$' | '*' | '~') => {
                            if cur.next() != Some('=') { return None; }
                            k
                        }
                        _ => return None,
                    };
                    cur.skip_ws();
                    let val = match cur.peek()? {
                        q @ ('"' | '\'') => {
                            cur.next();
                            let mut v = String::new();
                            loop {
                                let ch = cur.next()?;
                                if ch == '\\' {
                                    v.push(cur.next()?);
                                } else if ch == q {
                                    break;
                                } else {
                                    v.push(ch);
                                }
                            }
                            v
                        }
                        _ => {
                            let mut v = String::new();
                            while let Some(ch) = cur.peek() {
                                if ch == ']' || ch.is_whitespace() { break; }
                                v.push(cur.next()?);
                            }
                            v
                        }
                    };
                    cur.skip_ws();
                    if cur.next() != Some(']') { return None; }
                    match kind {
                        '=' => AttrOp::Equals(val),
                        '^' => AttrOp::Prefix(val),
                        '$' => AttrOp::Suffix(val),
                        '*' => AttrOp::Contains(val),
                        '~' => AttrOp::Word(val),
                        _ => return None,
                    }
                };
                comp.attrs.push((name, op));
                any = true;
            }
            ':' => {
                cur.next();
                let pname = cur.read_ident()?.to_ascii_lowercase();
                let p = match pname.as_str() {
                    "first-child" => Pseudo::FirstChild,
                    "last-child" => Pseudo::LastChild,
                    "first-of-type" => Pseudo::FirstOfType,
                    "last-of-type" => Pseudo::LastOfType,
                    "nth-child" | "nth-of-type" => {
                        if cur.next() != Some('(') { return None; }
                        cur.skip_ws();
                        let mut digits = String::new();
                        while cur.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                            digits.push(cur.next()?);
                        }
                        cur.skip_ws();
                        if cur.next() != Some(')') { return None; }
                        let n: usize = digits.parse().ok().filter(|&n| n >= 1)?;
                        if pname == "nth-child" { Pseudo::NthChild(n) } else { Pseudo::NthOfType(n) }
                    }
                    _ => return None,
                };
                comp.pseudos.push(p);
                any = true;
            }
            _ => break,
        }
    }
    any.then_some(comp)
}

fn matches_compound(node: &Handle, comp: &Compound) -> bool {
    let Some(t) = tag_name(node) else { return false };
    if let Some(ref want) = comp.tag && &t != want {
        return false;
    }
    if let Some(ref want_id) = comp.id && get_attr(node, "id").as_deref() != Some(want_id.as_str()) {
        return false;
    }
    if !comp.classes.is_empty() {
        let cls = get_attr(node, "class").unwrap_or_default();
        let list: Vec<&str> = cls.split_whitespace().collect();
        if !comp.classes.iter().all(|c| list.contains(&c.as_str())) {
            return false;
        }
    }
    for (k, op) in &comp.attrs {
        let Some(v) = get_attr(node, k) else { return false };
        let ok = match op {
            AttrOp::Exists => true,
            AttrOp::Equals(w) => &v == w,
            AttrOp::Prefix(w) => !w.is_empty() && v.starts_with(w.as_str()),
            AttrOp::Suffix(w) => !w.is_empty() && v.ends_with(w.as_str()),
            AttrOp::Contains(w) => !w.is_empty() && v.contains(w.as_str()),
            AttrOp::Word(w) => !w.is_empty() && v.split_whitespace().any(|x| x == w),
        };
        if !ok {
            return false;
        }
    }
    for p in &comp.pseudos {
        let Some(parent) = parent_of(node) else { return false };
        let sibs = element_children(&parent);
        let ok = match *p {
            Pseudo::FirstChild => sibs.first().is_some_and(|s| std::rc::Rc::ptr_eq(s, node)),
            Pseudo::LastChild => sibs.last().is_some_and(|s| std::rc::Rc::ptr_eq(s, node)),
            Pseudo::NthChild(n) => sibs.get(n - 1).is_some_and(|s| std::rc::Rc::ptr_eq(s, node)),
            Pseudo::FirstOfType => sibs.iter().find(|s| tag_name(s).as_deref() == Some(t.as_str())).is_some_and(|s| std::rc::Rc::ptr_eq(s, node)),
            Pseudo::LastOfType => sibs.iter().rev().find(|s| tag_name(s).as_deref() == Some(t.as_str())).is_some_and(|s| std::rc::Rc::ptr_eq(s, node)),
            Pseudo::NthOfType(n) => sibs.iter().filter(|s| tag_name(s).as_deref() == Some(t.as_str())).nth(n - 1).is_some_and(|s| std::rc::Rc::ptr_eq(s, node)),
        };
        if !ok {
            return false;
        }
    }
    true
}

fn matches_complex(node: &Handle, sel: &ComplexSelector) -> bool {
    let mut chain: Vec<&Compound> = Vec::with_capacity(1 + sel.rest.len());
    chain.push(&sel.first);
    for (_, c) in &sel.rest {
        chain.push(c);
    }
    matches_chain(node, &chain, &sel.rest, chain.len() - 1)
}

fn matches_chain(node: &Handle, chain: &[&Compound], rest: &[(Combinator, Compound)], idx: usize) -> bool {
    if !matches_compound(node, chain[idx]) {
        return false;
    }
    if idx == 0 {
        return true;
    }
    let comb = rest[idx - 1].0;
    match comb {
        Combinator::Child => parent_of(node).is_some_and(|p| matches_chain(&p, chain, rest, idx - 1)),
        Combinator::Descendant => {
            let mut cur = parent_of(node);
            while let Some(p) = cur {
                if matches_chain(&p, chain, rest, idx - 1) {
                    return true;
                }
                cur = parent_of(&p);
            }
            false
        }
        Combinator::AdjacentSibling => {
            let Some(parent) = parent_of(node) else { return false };
            let sibs = element_children(&parent);
            let Some(pos) = sibs.iter().position(|s| std::rc::Rc::ptr_eq(s, node)) else { return false };
            pos > 0 && matches_chain(&sibs[pos - 1], chain, rest, idx - 1)
        }
        Combinator::GeneralSibling => {
            let Some(parent) = parent_of(node) else { return false };
            let sibs = element_children(&parent);
            let Some(pos) = sibs.iter().position(|s| std::rc::Rc::ptr_eq(s, node)) else { return false };
            sibs[..pos].iter().rev().any(|s| matches_chain(s, chain, rest, idx - 1))
        }
    }
}

fn find_first_match(root: &Handle, sels: &[ComplexSelector]) -> Option<Handle> {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if matches!(node.data, NodeData::Element { .. }) && sels.iter().any(|s| matches_complex(&node, s)) {
            return Some(node);
        }
        let kids = node.children.borrow();
        for c in kids.iter().rev() {
            stack.push(c.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <meta charset="utf-8">
  <base href="https://evil.example/">
  <meta http-equiv="refresh" content="0;url=https://evil.example/">
  <style>
    :root { --ink: #222; }
    .root .chart { color: var(--ink); }
    #tip { position: fixed; pointer-events: none; opacity: 0; }
  </style>
</head>
<body>
  <div id="root" class="root">
    <nav id="top-nav">Navigation</nav>
    <main>
      <section id="sec-a">
        <p>Intro text</p>
      </section>
      <div class="grid">
        <figure id="fig-1" class="chart">
          <svg viewBox="0 0 100 40"><rect class="hit" width="10" height="10"/></svg>
        </figure>
      </div>
      <section id="sec-table">
        <table><tbody><tr><td>Row 1</td></tr></tbody></table>
      </section>
    </main>
    <div id="tip" role="status" aria-live="polite"></div>
  </div>
  <script>window.__ran = true;</script>
</body>
</html>"#;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn isolates_target_keeps_ancestors_and_external_tooltip() {
        let res = prepare_html(SAMPLE_HTML, &PrepareOptions { selector: Some("#fig-1"), allow_scripts: false, presentation_fit: false }).unwrap();
        assert!(res.has_scripts);
        assert_eq!(res.matched_summary.as_deref(), Some("figure#fig-1"));
        // Scripts stripped by default and CSP forbids scripts & network.
        assert!(!res.html.contains("window.__ran"));
        assert!(res.html.contains("script-src 'none'"));
        assert!(res.html.contains("connect-src 'none'"));
        // Dangerous <base> and <meta refresh> removed.
        assert!(!res.html.contains("evil.example"));
        // Target, ancestors, and external tooltip marked properly.
        assert!(res.html.contains("data-paw-embed-target=\"1\""));
        assert!(res.html.contains("data-paw-embed-ancestor=\"1\""));
        assert!(res.html.contains("id=\"tip\""));
        assert!(res.html.contains("data-paw-embed-overlay=\"1\""));
        // Original ancestor CSS preserved intact.
        assert!(res.html.contains(".root .chart"));
    }

    #[test]
    fn allow_scripts_keeps_script_but_enforces_no_network_csp() {
        let res = prepare_html(SAMPLE_HTML, &PrepareOptions { selector: Some("#sec-table"), allow_scripts: true, presentation_fit: false }).unwrap();
        assert!(res.html.contains("window.__ran"));
        assert!(res.html.contains("script-src 'unsafe-inline'"));
        assert!(res.html.contains("connect-src 'none'"));
        assert!(res.html.contains("frame-src 'none'"));
    }

    #[test]
    fn missing_selector_errors_instead_of_showing_whole_report() {
        let err = prepare_html(SAMPLE_HTML, &PrepareOptions { selector: Some("#does-not-exist"), allow_scripts: false, presentation_fit: false }).unwrap_err();
        assert!(matches!(err, PrepareError::SelectorNotFound(s) if s == "#does-not-exist"));
    }

    #[test]
    fn shell_never_combines_scripts_and_same_origin() {
        let s0 = shell_html("https://pawmd-embed.invalid/content/abc", false);
        assert!(s0.contains("sandbox=\"\""));
        assert!(!s0.contains("allow-same-origin"));
        let s1 = shell_html("https://pawmd-embed.invalid/content/abc", true);
        assert!(s1.contains("sandbox=\"allow-scripts\""));
        assert!(!s1.contains("allow-same-origin"));
    }

    #[test]
    fn selector_supports_combinators_and_nth() {
        let res = prepare_html(SAMPLE_HTML, &PrepareOptions { selector: Some("main > div.grid > figure.chart:nth-of-type(1)"), allow_scripts: false, presentation_fit: false }).unwrap();
        assert_eq!(res.matched_summary.as_deref(), Some("figure#fig-1"));
    }

    #[test]
    fn candidates_prefer_stable_ids() {
        let cands = extract_candidates(SAMPLE_HTML);
        assert!(cands.iter().any(|c| c.selector == "#fig-1"));
        assert!(cands.iter().any(|c| c.selector == "#sec-table"));
    }

    #[test]
    fn interactive_keeps_full_document_and_resolves_bookmark_anchors() {
        let res = prepare_interactive_html(
            SAMPLE_HTML,
            &["#fig-1", "#sec-table", "main > div.grid > figure.chart:nth-of-type(1)", "#missing"],
            Some("#sec-table"),
            false,
            false,
        )
        .unwrap();
        // Full document preserved: no ISOLATION_CSS hiding siblings.
        assert!(!res.html.contains("data-paw-embed-ancestor"));
        assert!(!res.html.contains("display: none !important"));
        assert!(res.html.contains("id=\"fig-1\""));
        assert!(res.html.contains("id=\"sec-table\""));
        // Scripts still stripped when allow_scripts == false.
        assert!(!res.html.contains("window.__ran"));
        assert!(res.html.contains("script-src 'none'"));
        assert_eq!(res.initial_anchor.as_deref(), Some("sec-table"));
        assert!(res.anchors.iter().any(|a| a.selector == "#fig-1" && a.anchor_id == "fig-1"));
        assert!(res.anchors.iter().any(|a| a.selector == "#sec-table" && a.anchor_id == "sec-table"));
        // Missing selector is skipped without aborting full-page interactive view.
        assert!(!res.anchors.iter().any(|a| a.selector == "#missing"));
    }

    #[test]
    fn interactive_synthesizes_anchor_id_when_element_has_none() {
        let html = "<!doctype html><html><body><section><h2>Results</h2><p>Hi</p></section></body></html>";
        let res = prepare_interactive_html(html, &["section > h2"], Some("section > h2"), false, false).unwrap();
        let anchor = res.initial_anchor.as_deref().unwrap();
        assert!(anchor.starts_with("paw-bm-"));
        assert!(res.html.contains(&format!("id=\"{anchor}\"")));
        assert!(res.html.contains("data-paw-bm=\"1\""));
    }
}
