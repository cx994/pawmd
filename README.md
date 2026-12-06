<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/logo-horizontal-dark.png">
    <img src="./assets/readme/logo-horizontal.png" width="300" alt="PawMD logo with red panda mascot">
  </picture>
</p>

<p align="center">
  <b>Fast, local-first Markdown notes in Rust + GPUI — with floating desktop sticky notes and timed reminders.</b><br>
  Zero Electron, zero WebView. Plain files on disk, independent desktop sticky cards, and reminders that do not get missed.
</p>

<p align="center">
  <b>English</b> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-3B2010?style=flat-square" alt="Windows, macOS and Linux">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-D96B27?style=flat-square&logo=rust&logoColor=white" alt="Built with Rust and GPUI">
  <img src="https://img.shields.io/badge/storage-Local--First%20Markdown-8C6D55?style=flat-square" alt="Local-First Markdown">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6E472B?style=flat-square" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#native-markdown--local-first-notes"><b>Markdown Notes</b></a> ·
  <a href="#desktop-sticky-notes">Desktop Stickies</a> ·
  <a href="#cross-document-todos--timed-reminders">Timed Reminders</a> ·
  <a href="#how-it-works">How It Works</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#cli--mcp-for-ai-agents">CLI &amp; MCP</a>
</p>

<p align="center">
  <img src="docs/images/readme-write.webp" width="100%" alt="PawMD native Markdown and rich-text editor with headings, inline LaTeX math, and tables">
</p>

**PawMD** is a native desktop Markdown & rich-text notes app built on Rust and GPUI (forked from Quiet `0.2.3`). Every note lives as a plain `.md` or `.xml` file inside your own local folder (`~/Documents/PawMD Notes`), while any sticky note or document can float directly on your desktop and any checkbox can fire a timed, always-on-top reminder.

## Native Markdown & Local-First Notes

At its core, PawMD is a calm, GPU-rendered Markdown workspace designed for large local libraries with zero browser overhead:

- **In-place Markdown & rich blocks:** Edit plain `.md` files directly or rich `.xml` documents (Feishu DocxXML compatible) with headings, callouts, multi-column layouts, merged-cell tables, syntax-highlighted code blocks, Mermaid diagrams, inline/block LaTeX math, `[[backlinks]]`, and embedded SQLite data tables.
- **Real folders & painless migration:** Open any local folder without importing into a proprietary database. Built-in importers bring over vaults from **Obsidian** (preserving `[[wikilinks]]`), **Logseq**, **SiYuan**, **Typora**, and **iA Writer**; export cleanly to Markdown or PDF.
- **Native Excalidraw whiteboards:** Embed whiteboards inside notes or work in standalone `.excalidraw` files with shapes, bound arrows, freehand ink, frames, and canvas sticky notes.
- **Focused writing ergonomics:** Focus Mode, Typewriter Mode, Paragraph Focus (`Ctrl+Shift+F` / `⌘⇧F`), Vim mode, automatic version snapshots, 4 built-in themes (Craft, Feishu, Notion, Obsidian) with dark mode, custom CSS ([docs/THEMES.md](docs/THEMES.md)), and 10 interface languages.

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/readme-home.webp" width="100%" alt="PawMD workspace with real local folders in the sidebar and card stacks in the folder overview">
    </td>
    <td width="50%">
      <img src="docs/images/readme-board.webp" width="100%" alt="PawMD built-in Excalidraw-style whiteboard with diagrams, arrows, and sketches">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>Real local folders &amp; card stacks</sub></td>
    <td align="center"><sub>Embedded &amp; standalone <code>.excalidraw</code> whiteboards</sub></td>
  </tr>
</table>

## Desktop Sticky Notes

Keep transient notes organized inside your Markdown library—and choose exactly which ones stay visible on your desktop:

<p align="center">
  <img src="./assets/readme/stickies-view.webp" width="100%" alt="PawMD Stickies manager showing desktop-pinned sticky cards and notes organized inside the Sticky Notes folder">
</p>

- **Dedicated `Sticky Notes/` folder + sidebar manager:** Every new sticky note is saved as a standard `.md` file inside one real folder (`Sticky Notes/` or `便签/` in Simplified Chinese) and stays visible in your normal folder tree. Open **Stickies** in the sidebar to see what is pinned to your desktop versus kept in the folder, create a note or pin immediately, hide/show all floating cards, or pick the default target for `Alt+Q`.
- **Pin any document to the desktop:** Not limited to the sticky folder—right-click any Markdown or rich document anywhere in your library (or use the document `…` menu) to pin it onto the desktop, with its source folder shown as a badge.
- **Independent floating light rich-text cards:** Each pinned note opens as its own frameless, transparent floating window with drag-to-move, bottom-right resize, fold-to-titlebar, opacity presets, and always-on-top toggle. Cards render headings, paragraphs, nested lists, quotes, code previews, inline formatting, and interactive checkboxes with 6-second Undo—plus a bottom quick-append bar. Closing (`×`) unpins the card without deleting the `.md` file.
- **Edge-docked capsule hub (`Alt+Shift+S`):** A compact 3-state capsule rests on your left or right screen edge (shrinking to a 42 px quiet bookmark when clear) so you can peek at today's todos and jump to or toggle desktop stickies at a glance.

## Cross-Document Todos & Timed Reminders

Turn checkboxes across any Markdown note into an always-reliable desktop reminder loop:

<p align="center">
  <img src="./assets/readme/hero.webp" width="100%" alt="PawMD desktop companion showing the edge-docked sticky capsule, timed todo reminders, and global Alt+Q quick capture bar">
</p>

| Capability | What it does | Entry point |
| --- | --- | --- |
| **Global Quick Capture (`Alt+Q`)** | Summon a frameless 520 × 48 bar over any application. Press `Tab` to switch between **Todo** and **Sticky Note** without losing your draft; natural-time input (`18:30`, `tomorrow 09:00`, `15m`) turns into a live time chip; press `Enter` to save and return focus immediately. | `Alt+Q` anywhere |
| **Cross-Document Todo Aggregation** | Automatically scans checkboxes and inline reminders across every `.md` and `.xml` file into **Overdue / Today / Upcoming / All / Done**, keeping source notes and todo views in sync. | Sidebar › **Todos & Reminders** |
| **Strong Timed Alerts & Catch-Up** | A singleton background scheduler catches up missed reminders across sleep or restarts (7-day window) and pops an always-on-top alert card with one-click **Complete**, **Snooze** (`+15m` / `+1h` / Tomorrow), **Jump to Note**, and **Nag Mode**. | Automatic on due time |
| **System Tray Residency (Windows)** | Native `Shell_NotifyIconW` tray icon keeps timed reminders running after closing the main window, with one-click access to **Show/Hide All Desktop Stickies**, Edge Capsule, `Alt+Q` Capture, and Do Not Disturb. | System tray |

## How It Works

<p align="center">
  <img src="./assets/readme/architecture.svg" width="100%" alt="PawMD architecture diagram: local files in PawMD Notes connect through the shared fdl_core Rust engine to both the GPUI desktop app and the paw CLI and MCP server">
</p>

- **Zero lock-in, clean Markdown files:** Default library lives at `~/Documents/PawMD Notes` (internal metadata and snapshots in `.pawmd/`). Desktop sticky pin lists, window bounds, opacity, and fold state live separately in local app data (`sticky_desktop.json`), keeping your `.md` files clean and portable.
- **One atomic engine across desktop & CLI:** Both `pawmd` (GPUI desktop app) and `paw` (CLI / MCP server) edit documents through the GPUI-free `fdl_core::editor::Core`, sharing block invariants, write locks, and automatic snapshots.

## Quick Start

### 1. Clone and build from source

Requires the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml). On Windows, run inside a Visual Studio Developer Shell (or ensure Windows SDK `rc.exe` is on `PATH`).

```sh
git clone https://github.com/cx994/pawmd.git
cd pawmd

# Build the desktop app (pawmd) and CLI/MCP binary (paw)
cargo build --release

# Launch against an isolated temporary library (safe for trying out)
PAWMD_HOME=/tmp/pawmd-demo ./target/release/pawmd
```

On Windows PowerShell:

```powershell
$env:PAWMD_HOME = "$env:TEMP\pawmd-demo"
.\target\release\pawmd.exe
```

### 2. Try the 10-second loop

1. Write a Markdown note with checkboxes (`- [ ] Ship v1.0`), or open **Stickies** in the sidebar and click **New & Pin to Desktop** to float a sticky card.
2. Press **`Alt+Q`** from any app, type `Review release notes 18:30`, and hit **`Enter`** to schedule a timed reminder (or press **`Tab`** to append directly to your default sticky note).
3. Press **`Alt+Shift+S`** to toggle the screen-edge capsule whenever you want today's tasks and pinned stickies at a glance.

### 3. Verify locally

```sh
cargo test --release -p fdl_core -p paw_cli -p pawmd
cargo clippy --workspace --all-targets -- -D warnings
```

## CLI & MCP for AI Agents

`paw` builds alongside `pawmd` and speaks both human-readable / JSON CLI output and JSON-RPC 2.0 over stdio as an MCP server (`paw mcp`):

```sh
# Inspect folders and today's cross-document tasks
paw ls
paw todos --status today

# Add a timed todo with natural date parsing
paw todo add "Work/Daily" "Prepare architecture review" --due "tomorrow 09:30"

# Snooze a reminder by block ref
paw remind snooze "Work/Daily#3~k7f2" --for 15m

# Start the MCP server (tools: `paw` and `paw_run`)
paw mcp
```

Connect PawMD to Claude Code, Codex, or any stdio MCP client:

```json
{
  "mcpServers": {
    "pawmd": {
      "command": "paw",
      "args": ["mcp"]
    }
  }
}
```

Full agent instructions live in [`skills/pawmd/SKILL.md`](skills/pawmd/SKILL.md) and [`skills/pawmd/references/guide.md`](skills/pawmd/references/guide.md) (also available via `paw skill`).

## Performance & Repository Map

Upstream Quiet measured frame processing over 100 consecutive operations in a **1-million-character** mixed document (549 chapters, Apple M5 Pro / 48 GiB, release build; see [docs/PERFORMANCE.md](docs/PERFORMANCE.md)):

| Operation | P50 | P95 | 120 Hz Frame Budget |
| --- | ---: | ---: | ---: |
| Typing | **5.06 ms** | 5.78 ms | 8.33 ms |
| Backspace | **4.99 ms** | 5.55 ms | 8.33 ms |
| Scrolling | **2.08 ms** | 4.14 ms | 8.33 ms |

<details>
<summary><b>Repository map</b></summary>

| Path | Responsibility |
| --- | --- |
| `crates/core` (`fdl_core`) | GPUI-free document model, Markdown & DocxXML codecs, editing/undo engine, cross-doc task/reminder parser (`tasks.rs`), storage, and whiteboard core |
| `src/` (`pawmd`) | GPUI desktop app: workspace, Markdown/rich editor, whiteboard, Stickies manager (`stickies_view.rs`), floating sticky cards (`sticky_card.rs`), local pin state (`sticky_store.rs`), edge capsule (`sticky_note.rs`), `Alt+Q` capture (`quick_capture.rs`), tray (`tray.rs`), and strong alerts (`reminder_alert.rs`) |
| `crates/cli` (`paw_cli` / `paw`) | Command-line interface, QuickJS transactional script runner (`paw run`), and MCP server (`paw mcp`) |
| `skills/pawmd/` | Agent skill definition and command guide compiled into `paw skill` |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/FORMAT.md](docs/FORMAT.md) for deeper internals.

</details>

## License & Credits

- **Fork Heritage:** PawMD is forked from [Quiet (`s1dashu/quiet-md`)](https://github.com/s1dashu/quiet-md) `0.2.3`. Credit for the original GPUI notes, whiteboard, database, and DocxXML architecture goes to the Quiet authors and contributors.
- **Code License:** Licensed under the [MIT License](LICENSE). Third-party crates, fonts, and assets are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
- **Brand & Icons:** The **PawMD** name and hand-drawn red panda app icon (`assets/branding/app-icon.png`) are original to this fork, replacing upstream's non-MIT brand assets.
- **Third-Party UI Icon Notice:** As inherited from upstream, the internal UI icons in `assets/icons/` (82) and `assets/editor-icons/` (24) are under a commercial Nucleo license—do not extract or redistribute them independently.
