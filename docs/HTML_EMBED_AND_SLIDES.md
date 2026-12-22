# Embedded HTML & Fullscreen Slide Presentations

PawMD supports embedding self-contained local HTML reports/charts into notes and presenting any note as a paginated fullscreen slide deck.

Use Windows with the Microsoft Edge WebView2 Runtime for preview and interaction. Keep each HTML file within 16 MiB. Put styles, scripts and chart data in the file itself. The embedded page cannot load a CDN or a neighboring file. PawMD saves a copy in the library, so you can move the original after importing it.

## 1. Embedded HTML (`BlockKind::HtmlEmbed`)

### Inserting an HTML embed
- **Slash menu**: Type `/嵌入 HTML` (or `/html`, `/embed`) in any `.md` or `.xml` note.
- **Context menu**: Right-click → **Insert (插入)** → **嵌入 HTML**.
- In the dialog you can:
  1. **Choose a local `.html` / `.htm` file**: copied into the library's `.assets/files/<uuid>/<name>` directory (tracked automatically for copy, move, undo, and unused-asset cleanup).
  2. **Paste HTML source**: saved into `.assets/files/<uuid>/<name>.html`.
  3. **Reuse an HTML report already in this note**: embed multiple independent charts/tables from the same HTML file without duplicating it.

### Picking multiple regions & resizing frames
- Click **选区 (Region)** on any embedded HTML block to change its region, or click **+ 添加区域 (+ Region)** on the block header to append additional regions from the same HTML file without duplicating it.
- On Windows (WebView2), the picker renders the page with **all untrusted scripts stripped**, lets you click any chart, table, or container, and provides **扩大到父级 (Expand to Parent)** / **缩小到子级 (Narrow to Child)** controls, a quick candidate list (with `+` quick-add buttons), and an editable CSS selector field (preferring stable `#id` selectors such as `#fig-1c`).
- Click **+ 加入列表 (+ Add to List)** to queue multiple distinct regions in a single picker session, and insert them either stacked vertically or in 2-column side-by-side rows (in `.xml` documents).
- Clear the selector (or click **改用整页 / Use Whole Page**) to show the whole document.
- Isolation preserves the original DOM hierarchy, ancestor CSS, and floating external tooltips/overlays (e.g., `role="status"` / `role="tooltip"` / `position: fixed` overlays) by hiding unrelated siblings rather than tearing the node out of its document.
- If a saved selector no longer matches any element in the HTML file, PawMD shows an explicit error and **never** silently falls back to rendering the entire report.

### Static preview, free frame resize & full-page bookmark interaction
- By default, each HTML embed renders as a cached static PNG preview isolated to its pinned selector region (zero persistent browser process per block).
- Drag the **right edge** to adjust width, the **bottom handle** to adjust height, or the **bottom-right corner** to adjust both width and height simultaneously (double-click any handle to reset).
- Click **交互 (Interact)** (or click the preview) on Windows to activate an in-place sandboxed WebView2 showing the **full HTML document** (all sections and charts stay accessible) while scrolling directly to the pinned bookmark selector.
- Interactive mode includes a collapsible two-section **书签 (Bookmarks)** sidebar listing all pinned regions for the same HTML file in the current note alongside an auto-extracted document outline (`h1`–`h3`, `figure`, `section`, `table`, `#id` elements). Click any item to jump via zero-JS URL fragment anchors (works even with scripts disabled), or click **设封面 (Pin)** to update the block's static cover region without leaving interactive mode.
- Press **Esc** or click outside / **退出交互 (Done)** to close the interactive WebView2 and return focus to the editor.
- On macOS, Linux, and Web (wasm32), HTML embeds preserve full document round-trip data, selector editing, and candidate picking with a safe read-only summary fallback.

### Security & sandboxing
- **No scripts by default**: `<script>`, inline `on*` handlers, and `javascript:` URLs are stripped before loading; CSP enforces `script-src 'none'`; the iframe uses `sandbox=""` and WebView2 sets `IsScriptEnabled(false)`.
- **Explicit content-hash script authorization**: clicking **允许脚本 (Allow JS)** prompts for confirmation bound to the exact SHA-256 digest of the attachment file. If the attachment content changes, trust is automatically revoked.
- **Strict isolation even when scripts are allowed**:
  - Loaded from a virtual origin via `WebResourceRequested` (never unconstrained `file://`, never injected into host DOM).
  - The iframe uses `sandbox="allow-scripts"` and **never** grants `allow-same-origin`.
  - All external network requests, `file://` fetches, host objects, external navigations, popups (`NewWindowRequested`), permissions, and downloads are blocked.
  - Printing and HTML/PDF export show the embed label. Use PawMD's presentation mode to show the live chart.

### Storage formats
- **Markdown (`.md`)**:
  ```markdown
  <!-- paw:html selector="#fig-1c" label="Figure 1c" width="560" height="420" -->
  [report.html](.assets/files/u1/report.html)
  ```
  Plain links (`[report.html](...)`), HTML code blocks, and regular attachments remain unchanged.
- **DocxXML (`.xml`)**:
  ```xml
  <html-embed path=".assets/files/u1/report.html" name="report.html" selector="#fig-1c" label="Figure 1c" width="560" height="420"/>
  ```

---

## 2. Dedicated Slide Break & Fullscreen Presentation (`BlockKind::SlideBreak`)

### Inserting & moving slide breaks
- **Slash menu**: Type `/演示分页线` (or `/slide`, `/ppt`, `/fenye`).
- **Context menu**: Right-click → **Insert (插入)** → **演示分页线**.
- Drag the block handle to reorder slide breaks freely, or use undo/redo and copy/paste like any block.
- **Markdown (`.md`)**: top-level standalone line `<!-- paw:slide -->` — completely separate from regular `---` horizontal rules, YAML front matter, and code examples.
- **DocxXML (`.xml`)**: `<slide-break/>`.

### Presenting slides
- **Top bar**: Click the **Play (演示)** button to start from the current slide.
- **Document `…` menu**: Choose **从头演示放映 (Present from Start · F5)** or **从当前页演示 (Present from Current Slide · Shift+F5)**.
- **Inline badge**: Click **从此页放映 (Present here)** on any slide break line.
- **Controls**:
  - `→` / `↓` / `PageDown` / `Space`: Next slide
  - `←` / `↑` / `PageUp` / `Backspace`: Previous slide
  - `Home` / `End`: First / last slide
  - `V` / `1`, `H` / `2`, `P` / `3`, `E` / `4`: Switch between Pointer, Highlighter (荧光笔), Pen (标注笔), and Eraser (橡皮擦) — with 5 colors, 3 stroke widths, per-slide `Ctrl+Z` undo, and clear slide ink
  - `C`: Collapse or expand foldable content on the current slide (or click any heading, nested list/todo/paragraph, code block, callout, quote, or HTML embed toggle individually; starts from the source document's existing fold state without mutating it)
  - `N`: Toggle the right-hand **演示笔记 (Slide Notes)** drawer to capture per-slide bullets or todos (`Enter` adds, `Shift+Enter` newline), copy as Markdown, or append grouped by slide into the source document (undoable via `Ctrl+Z`)
  - `Esc`: Layered exit — closes dialogs, blurs note input, leaves interactive HTML, returns to Pointer tool, prompts to save unsaved slide notes, and finally exits presentation restoring original window state and caret/scroll position.
- Slides group the current live read-only document state and pin the current section's level-1 heading (`# H1`, inherited across subsequent slides, or falling back to the document title before any H1) in the top-left corner; images and embedded HTML figures adapt to available slide height, while long Markdown/DocxXML/HTML tables scroll internally. Ink strokes are stored per slide for the active session in slide-content coordinates so annotations scroll with content.
