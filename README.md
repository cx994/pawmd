<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/logo-horizontal-dark.png">
    <img src="./assets/readme/logo-horizontal.png" width="280" alt="PawMD logo">
  </picture>
</p>

<p align="center">
  <b>A fast, local-first Markdown notes app in Rust + GPUI — with desktop sticky notes and timed reminders.</b>
</p>

<p align="center">
  <b>English</b> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-3B2010?style=flat-square" alt="Windows, macOS and Linux">
  <img src="https://img.shields.io/badge/Rust%20%2B%20GPUI-Native-D96B27?style=flat-square&logo=rust&logoColor=white" alt="Rust and GPUI">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6E472B?style=flat-square" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/images/readme-write.webp" width="100%" alt="PawMD native Markdown and rich-text editor">
</p>

**PawMD** uses a native editor and stores your notes as plain `.md` and `.xml` files in local folders (`~/Documents/PawMD Notes`). You can float notes on the desktop and turn checkboxes into timed reminders.

## Highlights

- **Local-First Markdown & Whiteboards** — Edit `.md` files in place or rich `.xml` documents with tables, syntax-highlighted code, Mermaid, LaTeX math, `[[backlinks]]`, local SQLite tables, and built-in `.excalidraw` whiteboards. Supports Focus/Vim modes, dark themes, custom CSS, and imports from Obsidian, Logseq, SiYuan, Typora, and iA Writer.
- **Desktop Sticky Notes** — Manage stickies in one `Sticky Notes/` folder and pin any note in your library to the desktop as an independent transparent floating card (draggable, resizable, foldable, interactive checkboxes). Unpinning removes the card without deleting the `.md` file; `Alt+Shift+S` toggles a compact screen-edge capsule.
- **Timed Reminders & Quick Capture** — Press `Alt+Q` from any app to add a sticky note or a timed task (`18:30`, `tomorrow 09:00`). Checkboxes across all notes aggregate into a single **Todos & Reminders** view with background tray residency and always-on-top alerts (Complete, Snooze, Jump to Note).
- **CLI & MCP for AI Agents** — Ships with `paw` CLI and `paw mcp` so Claude Code, Codex, or scripts can read notes, query todos, and set reminders through the same local engine ([agent guide](skills/pawmd/SKILL.md)).
- **Research workspace** — Open Settings → Agent → Open Research or run `pawmd --research` to review one case, trace evidence and keep case notes and tasks separate from the main library. The sidebar shortcut is off by default. [Setup guide in Chinese](docs/RESEARCH.md).

<table>
  <tr>
    <td width="50%">
      <img src="./assets/readme/stickies-view.webp" width="100%" alt="PawMD Stickies manager">
    </td>
    <td width="50%">
      <img src="./assets/readme/hero.webp" width="100%" alt="PawMD edge capsule, timed reminders, and Alt+Q quick capture">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>Stickies folder &amp; desktop pin manager</sub></td>
    <td align="center"><sub>Edge capsule, timed reminders &amp; <code>Alt+Q</code> capture</sub></td>
  </tr>
</table>

## Take a note to another computer

Choose **Download → Portable Note** in the note or sidebar menu. Copy the single `.pawmd.html` file to another computer. Double-click it to read offline in a browser, or use **Open File** or **Import → Open Portable Note** in PawMD to create an editable copy. Export again to share your edits.

The package contains the current note, library images and cover, **complete HTML attachments**, and a snapshot of each selection. Check the entire source before sharing a selected region. A snapshot shows one viewport of a long page. Files, external databases and pictures outside the library need to be removed or replaced with library images first.

Windows uses the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) to generate new snapshots and enable embedded interaction. If it is missing, click **Get WebView2 installer**, run the installer and click **Check again**. Reading and presenting saved snapshots works without the runtime. Script permissions stay on the original device.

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

### CLI & MCP

```sh
paw ls
paw todos --status today
paw todo add "Work/Daily" "Review release checklist" --due "tomorrow 09:30"
paw mcp   # stdio MCP server for Claude Code / Codex
```

<details>
<summary><b>Architecture, screenshots &amp; docs</b></summary>

<p align="center">
  <img src="./assets/readme/architecture.svg" width="100%" alt="PawMD architecture diagram">
</p>

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/readme-home.webp" width="100%" alt="PawMD folder overview">
    </td>
    <td width="50%">
      <img src="docs/images/readme-board.webp" width="100%" alt="PawMD whiteboard view">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>Real local folders &amp; card stacks</sub></td>
    <td align="center"><sub>Built-in <code>.excalidraw</code> whiteboard</sub></td>
  </tr>
</table>

- Architecture & internals: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [docs/FORMAT.md](docs/FORMAT.md)
- Performance (1M-char doc at 120 Hz): [docs/PERFORMANCE.md](docs/PERFORMANCE.md)
- Themes & custom CSS: [docs/THEMES.md](docs/THEMES.md)
- Tests & checks: `cargo test --release -p fdl_core -p paw_cli -p pawmd` and `cargo clippy --workspace --all-targets -- -D warnings`

</details>

## License & Credits

- Forked from [Quiet (`s1dashu/quiet-md`)](https://github.com/s1dashu/quiet-md) `0.2.3`.
- Code is [MIT licensed](LICENSE); third-party crates and fonts are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
- The **PawMD** name and red panda icon are original to this fork. Internal UI icons in `assets/icons/` and `assets/editor-icons/` are inherited under a commercial Nucleo license—do not redistribute them independently.
