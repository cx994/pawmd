<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/logo-horizontal-dark.png">
    <img src="./assets/readme/logo-horizontal.png" width="280" alt="PawMD logo">
  </picture>
</p>

<p align="center">
  <b>A fast, local-first Markdown notebook built for the daily research loop — quick desktop capture, structured todos &amp; timed alerts, experiment synthesis, and one-key lab meeting slides.</b>
</p>

<p align="center">
  <b>English</b> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-242422?style=flat-square" alt="Windows, macOS and Linux">
  <img src="https://img.shields.io/badge/Rust%20%2B%20GPUI-Native-D97757?style=flat-square&logo=rust&logoColor=white" alt="Rust and GPUI native rendering">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6F6D68?style=flat-square" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/images/readme-write.webp" width="100%" alt="PawMD native editor showing a Hodgkin-Huxley scientific note with LaTeX math and figure">
</p>

**PawMD** is a native Rust + GPUI desktop notebook that keeps every note as plain `.md`, `.xml`, `.sqlite`, and `.excalidraw` files inside real local folders (`~/Documents/PawMD Notes`). Instead of scattering paper jottings, lab todos, experiment logs, and weekly slides across separate apps, everything stays in one local library — readable by both you and your AI coding agents.

<p align="center">
  <img src="./assets/readme/workflow.svg" width="100%" alt="PawMD four-stage research workflow: Quick Capture, Todos and Timed Alerts, Experiment Synthesis, and Lab Meeting Slides">
</p>

## Built for the Research Workflow

### 1. Quick Capture & Desktop Stickies
- **Capture from anywhere (`Alt+Q`)** — Jot down a paper insight, hyper-parameter note, or timed reminder (`18:30`, `tomorrow 09:00`) from a PDF reader, terminal, or IDE without switching context.
- **Floating desktop cards & edge capsules (`Alt+Shift+S`)** — Manage stickies in `Sticky Notes/` and pin any note in your library to the desktop as a transparent floating card (draggable, resizable, foldable, interactive checkboxes) or fold it into a compact screen-edge capsule. Closing a card unpins it without deleting the `.md` file.

<p align="center">
  <img src="./assets/readme/stickies-view.webp" width="100%" alt="PawMD Stickies folder and desktop pin manager">
</p>

### 2. Structured Todos, Subtasks & Timed Alerts
- **`#tag` categories & subtask trees** — Organize checkboxes across papers, runs, and writing milestones with block-level `#tag` categories (`#exp`, `#paper`, `#meeting`) and nested subtasks.
- **Cross-doc aggregation & category capsules** — Todos across the entire library roll up into **Todos & Reminders** and can be pinned as independent category desktop cards or edge capsules with an **All / Today** quick switcher.
- **Tray residency & always-on-top alerts** — Scheduled tasks pop up on time with **Complete**, **Snooze**, and **Jump to Note** so running jobs, meetings, and deadlines never slip by.

### 3. Experiment Synthesis & Evidence Tracking
- **Scientific writing on plain files** — Edit `.md` files in place or rich `.xml` documents with LaTeX math, tables, syntax-highlighted code, Mermaid diagrams, `[[backlinks]]`, local `.sqlite` data tables, and built-in `.excalidraw` whiteboards. Ships with the warm-stone **Claude Soft** default theme, Focus / Vim modes, custom CSS, and imports from Obsidian, Logseq, SiYuan, Typora, and iA Writer.
- **One-click local folder links (`/folder` / `Ctrl+K`)** — Paste, drag, or insert local paths to experiment output directories, datasets, or checkpoints; hover to inspect the path and open it directly in your system file manager.
- **Interactive HTML report embeds (`/html`)** — Attach self-contained local HTML reports (e.g. Plotly or benchmark outputs) and pick a single chart or table (`#fig-1c`) to display inline. Blocks render as lightweight cached previews by default and activate sandboxed in-place WebView2 interaction on click on Windows (scripts are stripped by default and opt-in per file SHA-256). See [HTML Embed & Slides Guide](docs/HTML_EMBED_AND_SLIDES.md).
- **Isolated Research Workspace (`pawmd --research`)** — Open **Settings → Agent → Open Research** (sidebar shortcut off by default) to review case judgements, trace evidence revisions, inspect local task receipts, and keep case annotations and retrospectives separate from your main library ([setup guide](docs/RESEARCH.md)).

### 4. Lab Meeting Slides & Portable Sharing
- **Present straight from your note (`/slide` + `F5`)** — Insert dedicated slide breaks (`<!-- paw:slide -->`) in an experiment summary and press `F5` (from start) or `Shift+F5` (from current slide) for fullscreen presentation. Formulas, tables, figures, and interactive HTML charts stay live inside the deck — no copy-pasting into PowerPoint.
- **Carry a single file to the meeting room (`.pawmd.html`)** — Choose **Download → Portable Note** to bundle the current note, library images, cover, **complete HTML attachments**, and static snapshots of each picked region into one offline `.pawmd.html` file. Double-click to read in any browser, or use **Open File** / **Import → Open Portable Note** in PawMD to create an editable copy.

> **Portable Note & Windows WebView2 notes:** A selected HTML region restricts display only—inspect the full HTML source before sharing, and note that a static snapshot covers one viewport of a long page. External databases, regular file attachments, and out-of-library images need to be removed or moved into the library first. On Windows, generating new snapshots or interacting with embedded HTML uses the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (PawMD detects it automatically with **Get WebView2 installer** and **Check again**); reading and presenting saved snapshots works without it, and script permissions stay on the original device.

## Quick Start

Requires the Rust toolchain in [`rust-toolchain.toml`](rust-toolchain.toml) (on Windows, ensure Windows SDK `rc.exe` is on `PATH`).

```sh
git clone https://github.com/cx994/pawmd.git
cd pawmd
cargo build --release

# Try safely with an isolated temporary library
PAWMD_HOME=/tmp/pawmd-demo ./target/release/pawmd
# PowerShell: $env:PAWMD_HOME = "$env:TEMP\pawmd-demo"; .\target\release\pawmd.exe
```

### CLI & MCP for Lab Scripts and AI Agents

`paw` and `paw mcp` operate through the exact same local engine (`fdl_core`), so Claude Code, Codex, or experiment scripts can summarize notes, update tables, or schedule follow-up todos safely alongside the desktop app ([agent guide](skills/pawmd/SKILL.md)).

```sh
paw ls
paw todos --status today --tree
paw todo add "Lab/Weekly" "Check ablation convergence" --category exp --due "tomorrow 09:30"
paw mcp   # stdio MCP server for Claude Code / Codex
```

<details>
<summary><b>Architecture, more screenshots &amp; documentation</b></summary>

<p align="center">
  <img src="./assets/readme/architecture.svg" width="100%" alt="PawMD architecture diagram showing local disk files, shared fdl_core Rust engine, GPUI desktop app, and paw CLI and MCP server">
</p>

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/readme-home.webp" width="100%" alt="PawMD folder overview with reading logs and research card stacks">
    </td>
    <td width="50%">
      <img src="docs/images/readme-board.webp" width="100%" alt="PawMD built-in Excalidraw research whiteboard view">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>Real local folders &amp; research card stacks</sub></td>
    <td align="center"><sub>Built-in <code>.excalidraw</code> whiteboard</sub></td>
  </tr>
</table>

- Embedded HTML & fullscreen slides: [docs/HTML_EMBED_AND_SLIDES.md](docs/HTML_EMBED_AND_SLIDES.md)
- Isolated Research Workspace: [docs/RESEARCH.md](docs/RESEARCH.md)
- Architecture & storage format: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [docs/FORMAT.md](docs/FORMAT.md)
- Performance (1M-char doc at 120 Hz): [docs/PERFORMANCE.md](docs/PERFORMANCE.md)
- Themes & custom CSS: [docs/THEMES.md](docs/THEMES.md)
- Tests & checks: `cargo test --release -p fdl_core -p paw_cli -p pawmd` and `cargo clippy --workspace --all-targets -- -D warnings`

</details>

## License & Credits

- Forked from [Quiet (`s1dashu/quiet-md`)](https://github.com/s1dashu/quiet-md) `0.2.3`.
- Code is [MIT licensed](LICENSE); third-party crates and fonts are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
- The **PawMD** name and red panda icon are original to this fork. Internal UI icons in `assets/icons/` and `assets/editor-icons/` are inherited under a commercial Nucleo license—do not redistribute them independently.
