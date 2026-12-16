<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/logo-horizontal-dark.png">
    <img src="./assets/readme/logo-horizontal.png" width="280" alt="PawMD Logo">
  </picture>
</p>

<p align="center">
  <b>基于 Rust + GPUI 的纯本地原生 Markdown 笔记软件，内置桌面悬浮便签与定时强提醒。</b>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>简体中文</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-3B2010?style=flat-square" alt="支持 Windows、macOS 和 Linux">
  <img src="https://img.shields.io/badge/Rust%20%2B%20GPUI-%E5%8E%9F%E7%94%9F%E6%B8%B2%E6%9F%93-D96B27?style=flat-square&logo=rust&logoColor=white" alt="Rust 与 GPUI 原生渲染">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6E472B?style=flat-square" alt="MIT 许可"></a>
</p>

<p align="center">
  <img src="docs/images/readme-write.webp" width="100%" alt="PawMD 原生 Markdown 与富文本编辑界面">
</p>

**PawMD** 使用原生编辑器，将笔记直接保存在本地文件夹（默认 `~/Documents/PawMD Notes`）的 `.md` 或 `.xml` 文件中。支持桌面便签和定时提醒。

## 核心能力

- **纯本地原生 Markdown 与白板** — 原地编辑 `.md` 或富文本 `.xml` 文档，支持表格、代码高亮、Mermaid、LaTeX 公式、`[[双链]]`、本地 SQLite 数据表与内置 `.excalidraw` 白板；支持专注 / Vim 模式、深色主题、自定义 CSS，以及从 Obsidian、Logseq、思源、Typora、iA Writer 导入。
- **桌面悬浮便签** — 所有便签集中收纳在 `便签/` 目录，文档库中任意笔记都可贴到桌面成为独立透明浮窗（可拖动、缩放、折叠、调透明度、勾选待办）。关闭浮窗只取消贴出、不删文件；按 `Alt+Shift+S` 可呼出屏幕贴边悬浮胶囊。
- **跨文档待办与定时强提醒** — 任意界面按 `Alt+Q` 随时记录便签或带时间待办（`18:30`、`明天 09:00`）。全库勾选框自动汇总至「待办与提醒」，支持系统托盘后台常驻与到期置顶强提醒（完成、推迟、跳回原文）。
- **CLI 与 MCP 协同** — 随程序附带 `paw` 命令行与 `paw mcp`，可让 Claude Code、Codex 或脚本通过同一本地引擎读写笔记与待办（见 [Agent 指南](skills/pawmd/SKILL.md)）。
- **[科研工作区](docs/RESEARCH.md)** — 在独立窗口按课题核对判断、更正历史与本地任务回执。可单独启用课题笔记和个人待办。侧栏入口默认关闭。

<table>
  <tr>
    <td width="50%">
      <img src="./assets/readme/stickies-view.webp" width="100%" alt="PawMD 便签管理界面">
    </td>
    <td width="50%">
      <img src="./assets/readme/hero-zh.webp" width="100%" alt="PawMD 贴边悬浮胶囊、定时提醒与 Alt+Q 速记">
    </td>
  </tr>
  <tr>
    <td align="center"><sub><code>便签/</code> 目录收纳与桌面贴出管理</sub></td>
    <td align="center"><sub>贴边胶囊、定时提醒与 <code>Alt+Q</code> 全局速记</sub></td>
  </tr>
</table>

## 换电脑查看和编辑笔记

在文档或侧栏笔记的「…」菜单中选择「下载 → 可移植文档包」。将生成的单个 `.pawmd.html` 文件复制到另一台电脑。双击可用浏览器离线阅读，也可以在 PawMD 中点「打开文件」或「导入 → 打开可移植文档包」，创建可编辑的副本。修改副本后需要重新导出才能更新文档包。

文档包包含当前笔记、库内图片和封面、**完整 HTML 附件**及各选区的静态预览。选区只限制展示范围，分享前请检查原件中的其他内容。长网页的静态预览仅展示一个视口。外部数据库、普通文件附件和库外图片需要先从笔记中移除或换成库内图片。

Windows 首次生成预览或在文档里交互时需要 [Microsoft Edge WebView2 运行时](https://developer.microsoft.com/zh-cn/microsoft-edge/webview2/)。缺少组件时，可点击「下载 WebView2 安装程序」，自行运行后点「重新检测」。没有运行时仍可阅读和放映包内的静态预览。原件的脚本权限不会随包转移。

## 快速开始

需要 [`rust-toolchain.toml`](rust-toolchain.toml) 对应的 Rust 工具链（Windows 下请确保 Windows SDK 的 `rc.exe` 在 `PATH` 中）。

```sh
git clone https://github.com/cx994/pawmd.git
cd pawmd
cargo build --release

# 使用独立临时目录试玩（不影响日常笔记）
PAWMD_HOME=/tmp/pawmd-demo ./target/release/pawmd
# PowerShell: $env:PAWMD_HOME = "$env:TEMP\pawmd-demo"; .\target\release\pawmd.exe
```

### CLI 与 MCP

```sh
paw ls
paw todos --status today
paw todo add "工作/今日待办" "评审发布清单" --due "明天 09:30"
paw mcp   # 启动 stdio MCP Server（接入 Claude Code / Codex）
```

<details>
<summary><b>架构图、更多截图与文档</b></summary>

<p align="center">
  <img src="./assets/readme/architecture-zh.svg" width="100%" alt="PawMD 架构图">
</p>

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/readme-home.webp" width="100%" alt="PawMD 本地目录与卡片概览">
    </td>
    <td width="50%">
      <img src="docs/images/readme-board.webp" width="100%" alt="PawMD 内置白板视图">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>真实本地文件夹与卡片概览</sub></td>
    <td align="center"><sub>内置 <code>.excalidraw</code> 原生白板</sub></td>
  </tr>
</table>

- 架构与文件格式：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [docs/FORMAT.md](docs/FORMAT.md)
- 性能基准（百万字文档 120 Hz 帧耗时）：[docs/PERFORMANCE.md](docs/PERFORMANCE.md)
- 主题与自定义 CSS：[docs/THEMES.md](docs/THEMES.md)
- 本地测试：`cargo test --release -p fdl_core -p paw_cli -p pawmd`、`cargo clippy --workspace --all-targets -- -D warnings`

</details>

## 开源许可与致谢

- 基于 [Quiet (`s1dashu/quiet-md`)](https://github.com/s1dashu/quiet-md) `0.2.3` 二次开发。
- 代码采用 [MIT License](LICENSE) 开源；第三方依赖与字体清单见 [THIRD_PARTY.md](THIRD_PARTY.md)。
- **PawMD** 名称及小熊猫图标为本分支原创；继承自上游的 `assets/icons/` 与 `assets/editor-icons/` 属商业 Nucleo 许可，请勿单独提取或再分发。
