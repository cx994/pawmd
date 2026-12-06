<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/logo-horizontal-dark.png">
    <img src="./assets/readme/logo-horizontal.png" width="300" alt="PawMD 彩铅手绘小熊猫横版 Logo">
  </picture>
</p>

<p align="center">
  <b>基于 Rust + GPUI 的纯本地原生 Markdown 笔记软件，内置桌面悬浮便签与定时强提醒。</b><br>
  无 Electron、无 WebView。普通文件直存本地，便签可随时贴上桌面，待办到期不错过。
</p>

<p align="center">
  <a href="README.md">English</a> · <b>简体中文</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-3B2010?style=flat-square" alt="支持 Windows、macOS 和 Linux">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-D96B27?style=flat-square&logo=rust&logoColor=white" alt="使用 Rust 和 GPUI 构建">
  <img src="https://img.shields.io/badge/storage-%E7%BA%AF%E6%9C%AC%E5%9C%B0%20Markdown-8C6D55?style=flat-square" alt="纯本地 Markdown">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6E472B?style=flat-square" alt="MIT 许可"></a>
</p>

<p align="center">
  <a href="#原生-markdown-与纯本地知识库"><b>Markdown 笔记</b></a> ·
  <a href="#桌面悬浮便签">桌面便签</a> ·
  <a href="#跨文档待办与定时强提醒">定时提醒</a> ·
  <a href="#工作机制">工作机制</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#cli-与-mcpai-agent-协同">CLI 与 MCP</a>
</p>

<p align="center">
  <img src="docs/images/readme-write.webp" width="100%" alt="PawMD 原生 Markdown 与富文本编辑界面，支持标题、行内 LaTeX 公式与表格">
</p>

**PawMD** 是一款基于 Rust 与 GPUI 打造的原生本地 Markdown 笔记软件（基于 Quiet `0.2.3` 二次开发）。你的所有笔记都以普通 `.md` / `.xml` 文件直接保存在本地文件夹中（默认 `~/Documents/PawMD Notes`）；同时支持将任意便签或文档独立贴在桌面上，并把笔记里的待办变成可靠的定时强提醒。

## 原生 Markdown 与纯本地知识库

PawMD 的核心是一套安静、顺滑、全程 GPU 绘制的本地 Markdown 写作引擎，专为大型本地笔记库设计：

- **原地编辑 Markdown 与富文本块：** 直接编辑本地 `.md` 文件，或使用兼容飞书 DocxXML 的 `.xml` 富文本文档；内置标题、高亮块、分栏、合并单元格表格、代码高亮、Mermaid 图表、行内/块级 LaTeX 公式、`[[双链]]` 与本地 SQLite 数据表。
- **真实文件夹与无缝迁移：** 原地打开电脑任意目录，不绑定私有数据库；内置 **Obsidian**（保留 `[[双链]]`）、**Logseq**、**思源笔记**、**Typora**、**iA Writer** 导入器，并支持导出 Markdown 或 PDF。
- **Excalidraw 风格原生白板：** 可直接嵌入文档或存为独立 `.excalidraw` 文件，支持图形、吸附箭头、手绘笔迹、画框与画布便签。
- **专注写作体验：** 支持专注模式、打字机模式、段落聚焦（`Ctrl+Shift+F` / `⌘⇧F`）、Vim 模式、自动版本快照、Craft / 飞书 / Notion / Obsidian 四套主题与深色模式、自定义 CSS（[docs/THEMES.md](docs/THEMES.md)）及 10 种界面语言。

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/readme-home.webp" width="100%" alt="PawMD 主工作区：左侧为真实本地文件夹树，右侧展示笔记卡片叠">
    </td>
    <td width="50%">
      <img src="docs/images/readme-board.webp" width="100%" alt="PawMD 内置 Excalidraw 风格白板，展示图形、连线箭头与手绘标注">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>真实本地目录树与卡片概览</sub></td>
    <td align="center"><sub>内嵌与独立 <code>.excalidraw</code> 原生白板</sub></td>
  </tr>
</table>

## 桌面悬浮便签

把零散便签整齐收纳在 Markdown 目录里，再按需决定哪几张贴到桌面上常驻可见：

<p align="center">
  <img src="./assets/readme/stickies-view.webp" width="100%" alt="PawMD 便签管理视图：集中管理已贴到桌面的便签卡与 便签/ 目录内的普通便签">
</p>

- **独立 `便签/` 目录 + 侧栏集中管理：** 每条新建便签都是 `便签/`（英文界面为 `Sticky Notes/`）目录下的标准 `.md` 文件，在左侧真实文件夹树中也完全可见。在侧栏 **便签** 视图中可一眼区分「已贴到桌面」与「目录内未贴出」，支持一键新建并贴桌面、全局隐藏/显示全部桌面便签，以及指定 `Alt+Q` 速记的默认目标便签。
- **任意文档皆可贴上桌面：** 不仅限于 `便签/` 目录，文档库中任意位置的 `.md` / `.xml` 笔记都可以通过右键菜单或文档 `…` 菜单直接「贴到桌面」，管理页会自动标注其来源目录。
- **独立透明悬浮轻富文本卡片：** 每张贴出的便签都是独立的无边框透明浮窗，支持拖动、右下角缩放、折叠成标题栏、透明度档位与置顶切换；卡内支持标题、段落、多级列表、引用、代码预览、行内样式与可勾选待办（附 6 秒一键撤销），底部带快速追加条。点击 `×` 只取消贴桌面，不删除本地 `.md` 文件。
- **贴边悬浮胶囊中枢（`Alt+Shift+S`）：** 三态悬浮胶囊轻贴屏幕左/右沿（无待办时收成 42 px 静默窄签），随时查看今日待办与全部已贴出的桌面便签。

## 跨文档待办与定时强提醒

把散落在任意 Markdown 笔记中的待办勾选框，直接串成一套不会漏掉的桌面定时提醒系统：

<p align="center">
  <img src="./assets/readme/hero-zh.webp" width="100%" alt="PawMD 桌面陪伴形态：展示右侧贴边悬浮胶囊、今日待办提醒与底部 Alt+Q 全局速记条">
</p>

| 能力模块 | 核心体验 | 触发入口 |
| --- | --- | --- |
| **全局速记条（`Alt+Q`）** | 在任意软件界面呼出 520 × 48 无边框浮条；按 `Tab` 无损切换「待办 / 便签」；实时识别自然时间（`18:30`、`明天 10:00`、`15m后`）并生成时间标签；回车落盘后立刻归还焦点给原应用。 | 全局快捷键 `Alt+Q` |
| **跨文档待办聚合** | 自动扫描全库 `.md` / `.xml` 中的待办与行内提醒，按 **已逾期 / 今日 / 即将 / 全部 / 已完成** 聚合，勾选状态与原文实时同步。 | 侧栏 › **待办与提醒** |
| **定时强提醒与离线补发** | 单例后台调度器支持电脑休眠或重启后 7 天内补发错过的提醒；到期弹出置顶强提醒窗口，支持一键 **完成**、**推迟**（`+15m` / `+1h` / 明天）、**跳回原文块** 与 **催办模式（Nag Mode）**。 | 到点自动触发 |
| **Windows 系统托盘常驻** | 原生 `Shell_NotifyIconW` 托盘驻留，关闭主窗后定时提醒依然在后台准时触发；右键可一键 **显示 / 隐藏全部桌面便签**、唤起贴边胶囊、`Alt+Q` 速记或切换勿扰模式。 | 系统托盘图标 |

## 工作机制

<p align="center">
  <img src="./assets/readme/architecture-zh.svg" width="100%" alt="PawMD 架构图：本地文件夹与 便签/ 目录经由共享 Rust 核心引擎 fdl_core，同时驱动 GPUI 桌面端与 paw CLI/MCP Server">
</p>

- **零锁定，Markdown 文件保持干净：** 默认文档库位于 `~/Documents/PawMD Notes`（元数据与历史快照存于 `.pawmd/`）；桌面便签的贴出列表、窗口坐标、透明度与折叠状态单独保存在本地应用数据 `sticky_desktop.json` 中，不污染你的 `.md` 内容。
- **桌面端与 CLI 共用同一内核：** 无论是 `pawmd` 桌面应用还是 `paw` 命令行 / MCP 工具，全部通过无 GPUI 依赖的 `fdl_core::editor::Core` 进行文档修改，共享块树校验、写入锁与自动版本快照。

## 快速开始

### 1. 克隆并从源码构建

需要 [`rust-toolchain.toml`](rust-toolchain.toml) 指定的 Rust 工具链。Windows 下请在 Visual Studio Developer Shell 中构建（或将 Windows SDK 的 `rc.exe` 加入 `PATH`）。

```sh
git clone https://github.com/cx994/pawmd.git
cd pawmd

# 编译桌面主程序（pawmd）与命令行 / MCP 工具（paw）
cargo build --release

# 使用独立临时库启动试玩（不改动日常目录）
PAWMD_HOME=/tmp/pawmd-demo ./target/release/pawmd
```

Windows PowerShell：

```powershell
$env:PAWMD_HOME = "$env:TEMP\pawmd-demo"
.\target\release\pawmd.exe
```

### 2. 10 秒体验核心闭环

1. 新建一篇 Markdown 笔记写下几条待办（`- [ ] 整理发布清单`），或打开侧栏 **便签** 点击 **新建并贴桌面**，立刻在桌面弹出一张独立悬浮便签卡。
2. 在任意应用里按 **`Alt+Q`**，输入 `评审发布清单 18:30` 回车生成定时提醒（或按 **`Tab`** 直接追加到默认桌面便签）。
3. 按 **`Alt+Shift+S`** 随时呼出/收起屏幕边缘的悬浮胶囊，一眼查看今日待办与桌面便签状态。

### 3. 本地测试与检查

```sh
cargo test --release -p fdl_core -p paw_cli -p pawmd
cargo clippy --workspace --all-targets -- -D warnings
```

## CLI 与 MCP（AI Agent 协同）

`paw` 随主程序一同构建，既支持命令行文本 / JSON 交互，也可通过 `paw mcp` 作为标准 stdio MCP Server 接入 Claude Code、Codex 等 AI Agent：

```sh
# 查看已打开的文档库与今日待办
paw ls
paw todos --status today

# 使用自然时间语法写入一条带提醒的待办
paw todo add "工作/今日待办" "准备架构评审" --due "明天 09:30"

# 通过块引用将提醒推迟 15 分钟
paw remind snooze "工作/今日待办#3~k7f2" --for 15m

# 启动 MCP Server（暴露 `paw` 与 `paw_run` 两个工具）
paw mcp
```

MCP 客户端配置示例：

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

完整的 Agent 使用指南见 [`skills/pawmd/SKILL.md`](skills/pawmd/SKILL.md) 与 [`skills/pawmd/references/guide.md`](skills/pawmd/references/guide.md)（也可运行 `paw skill` 输出）。

## 性能参考与仓库结构

以下为上游 Quiet 在 **100 万字**混合文档（549 章节、Apple M5 Pro / 48 GiB、Release 构建）中连续 100 次操作的实测帧耗时（详见 [docs/PERFORMANCE.md](docs/PERFORMANCE.md)）：

| 操作 | P50 | P95 | 120 Hz 单帧预算 |
| --- | ---: | ---: | ---: |
| 打字输入 | **5.06 ms** | 5.78 ms | 8.33 ms |
| 退格删除 | **4.99 ms** | 5.55 ms | 8.33 ms |
| 列表滚动 | **2.08 ms** | 4.14 ms | 8.33 ms |

<details>
<summary><b>查看仓库结构</b></summary>

| 路径 | 职责 |
| --- | --- |
| `crates/core`（`fdl_core`） | 独立于 GPUI 的文档模型、Markdown 与 DocxXML 编解码、编辑撤销引擎、跨文档待办/时间解析（`tasks.rs`）、存储与白板内核 |
| `src/`（`pawmd`） | GPUI 桌面端：主工作区、编辑器、白板、便签管理视图（`stickies_view.rs`）、桌面悬浮便签卡（`sticky_card.rs`）、本地贴出状态（`sticky_store.rs`）、贴边胶囊（`sticky_note.rs`）、`Alt+Q` 速记（`quick_capture.rs`）、系统托盘（`tray.rs`）与强提醒弹窗（`reminder_alert.rs`） |
| `crates/cli`（`paw_cli` / `paw`） | 命令行工具、QuickJS 事务脚本引擎（`paw run`）与 MCP Server（`paw mcp`） |
| `skills/pawmd/` | 编译进 `paw skill` 的 AI Agent 技能定义与命令参考 |

更多架构细节见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 与 [docs/FORMAT.md](docs/FORMAT.md)。

</details>

## 开源许可与致谢

- **上游致谢：** PawMD 基于 [Quiet (`s1dashu/quiet-md`)](https://github.com/s1dashu/quiet-md) `0.2.3` 二次开发。原生 GPUI 笔记、白板、数据库与 DocxXML 架构归功于 Quiet 原作者与社区贡献者。
- **代码许可：** 代码采用 [MIT License](LICENSE) 开源；第三方依赖与字体清单见 [THIRD_PARTY.md](THIRD_PARTY.md)。
- **品牌与图标：** **PawMD** 名称及彩铅手绘小熊猫应用图标（`assets/branding/app-icon.png`）为本二开版原创，已完全替换上游非 MIT 品牌资产。
- **内置 UI 图标提示：** 继承自上游的 `assets/icons/`（82 枚）与 `assets/editor-icons/`（24 枚）属商业 Nucleo 许可，请勿单独提取或再分发。
