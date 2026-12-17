<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/logo-horizontal-dark.png">
    <img src="./assets/readme/logo-horizontal.png" width="280" alt="PawMD Logo">
  </picture>
</p>

<p align="center">
  <b>面向科研日常的纯本地原生 Markdown 笔记 —— 顺手记、待办强提醒、实验记录汇总与组会直接放映，一站收进本地文件夹。</b>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>简体中文</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-242422?style=flat-square" alt="支持 Windows、macOS 和 Linux">
  <img src="https://img.shields.io/badge/Rust%20%2B%20GPUI-%E5%8E%9F%E7%94%9F%E6%B8%B2%E6%9F%93-D97757?style=flat-square&logo=rust&logoColor=white" alt="Rust 与 GPUI 原生渲染">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6F6D68?style=flat-square" alt="MIT 许可"></a>
</p>

<p align="center">
  <img src="docs/images/readme-write.webp" width="100%" alt="PawMD 原生编辑器展示含 LaTeX 公式与插图的科研笔记界面">
</p>

**PawMD** 基于 Rust + GPUI 原生构建，所有笔记以 `.md`、`.xml`、`.sqlite` 与 `.excalidraw` 明文文件保存在本地目录（默认 `~/Documents/PawMD Notes`）。无需在便签、待办、实验记录与 PPT 之间反复搬运，一份本地文档库串起科研全流程，同时支持 AI Agent 与脚本直接读写。

<p align="center">
  <img src="./assets/readme/workflow-zh.svg" width="100%" alt="PawMD 科研全链路工作流：顺手记与桌面便签、科研待办与定时强提醒、实验记录汇总与证据留存、组会汇报与跨机携带">
</p>

## 专为科研日常打磨的四件事

### 1. 顺手记与桌面便签
- **任意界面随手记（`Alt+Q`）** — 读论文 PDF、跑终端实验或写代码时，一键呼出速记框，记录灵感、超参或带时间待办（`18:30`、`明天 09:00`），不打断当前思路。
- **桌面透明浮窗与贴边胶囊（`Alt+Shift+S`）** — 便签集中收纳在 `便签/` 目录，文档库中任意笔记都可贴到桌面成为透明浮窗（拖动、缩放、折叠、直接勾选待办），或收折为屏幕边缘的贴边胶囊；关闭浮窗只取消贴出，不删除原 `.md` 文件。

<p align="center">
  <img src="./assets/readme/stickies-view.webp" width="100%" alt="PawMD 便签目录收纳与桌面贴出管理界面">
</p>

### 2. 科研待办、子任务与定时强提醒
- **`#标签` 分类与子任务树** — 用块级 `#标签`（如 `#实验`、`#论文`、`#组会`）拆分课题待办，并支持多层级子任务树拆解复杂实验步骤。
- **全库汇总与分类桌面胶囊** — 散落在各篇笔记中的勾选框自动汇总到「待办与提醒」，并可将单个分类独立贴出为桌面卡片或贴边胶囊，支持「全部 / 今日」一键切换。
- **系统托盘常驻与到期置顶强提醒** — 跑实验检查点、讨论会或截稿提醒到点直接置顶弹出，支持一键完成、推迟或跳回原笔记位置。

### 3. 实验记录汇总与证据留存
- **本地明文 + 科研富文本** — 原地编辑 `.md` 或富文本 `.xml` 文档，原生支持 LaTeX 公式、表格、代码高亮、Mermaid、`[[双链]]`、本地 `.sqlite` 数据表与内置 `.excalidraw` 白板；默认配备柔和暖灰 **Claude Soft** 主题，支持专注 / Vim 模式、自定义 CSS，以及 Obsidian、Logseq、思源、Typora、iA Writer 导入。
- **实验目录一键直达（`/folder` / `Ctrl+K`）** — 在记录中直接粘贴、拖入或插入本地实验输出目录、数据集或 checkpoint 路径，悬停预览完整路径，点击即在系统文件管理器中打开。
- **局部嵌入交互式 HTML 报告（`/html`）** — 导入单文件本地 HTML 报告（如 Plotly、评测或实验可视化结果），点选其中某张图表或表格（如 `#fig-1c`）嵌入正文；默认以轻量静态图预览，Windows 下点击即可在原地沙箱化 WebView2 中交互（默认剥离脚本，按文件 SHA-256 显式授权）。详见 [HTML 嵌入与演示指南](docs/HTML_EMBED_AND_SLIDES.md)。
- **独立科研工作区（`pawmd --research`）** — 通过「设置 → Agent → 打开科研」启动独立窗口（侧栏入口默认关闭），按课题核对判断依据、追踪修订历史与本地任务回执，并将课题批注与复盘笔记隔离存放在独立 Markdown 空间（见 [科研工作区指南](docs/RESEARCH.md)）。

### 4. 组会汇报与跨机携带
- **笔记原地变组会幻灯片（`/slide` + `F5`）** — 在实验汇总笔记中插入演示分页线（`<!-- paw:slide -->`），按 `F5`（从头放映）或 `Shift+F5`（从当前页放映）直接全屏汇报；公式、表格、插图与交互式 HTML 图表均可在放映中现场演示，免去再搬运做 PPT。
- **单文件离线带去会议室（`.pawmd.html`）** — 在文档或侧栏菜单选择「下载 → 可移植文档包」，将当前笔记、库内图片与封面、**完整 HTML 附件**及各选区静态预览打包为单个 `.pawmd.html` 文件。拷到另一台电脑后双击可用浏览器离线阅读，也可在 PawMD 中「打开文件」或「导入 → 打开可移植文档包」生成可编辑副本。

> **可移植文档包与 Windows WebView2 说明：** HTML 选区只限制展示范围，分享前请核对原 HTML 附件中的其他内容；长网页静态预览仅展示一个视口；外部数据库、普通文件附件和库外图片需先移除或换成库内图片。Windows 下首次生成预览或交互需要 [Microsoft Edge WebView2 运行时](https://developer.microsoft.com/zh-cn/microsoft-edge/webview2/)（PawMD 自动检测并提供「下载 WebView2 安装程序」与「重新检测」）；缺少运行时仍可阅读与放映包内静态预览，且原设备的脚本授权不会随包转移。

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

### CLI 与 MCP（科研脚本 & AI Agent 协同）

随程序附带的 `paw` 命令行与 `paw mcp` 复用同一套本地核心引擎（`fdl_core`），让 Claude Code、Codex 或实验脚本与桌面端安全共用一份文档库（详见 [Agent 指南](skills/pawmd/SKILL.md)）。

```sh
paw ls
paw todos --status today --tree
paw todo add "科研/本周实验" "核对消融实验收敛曲线" --category 实验 --due "明天 09:30"
paw mcp   # 启动 stdio MCP Server（直连 Claude Code / Codex）
```

<details>
<summary><b>架构图、更多截图与详细文档</b></summary>

<p align="center">
  <img src="./assets/readme/architecture-zh.svg" width="100%" alt="PawMD 架构图：本地文件夹、共享 fdl_core Rust 引擎、GPUI 桌面端与 paw CLI/MCP Server">
</p>

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/readme-home.webp" width="100%" alt="PawMD 本地目录与科研卡片概览">
    </td>
    <td width="50%">
      <img src="docs/images/readme-board.webp" width="100%" alt="PawMD 内置 Excalidraw 白板视图">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>真实本地文件夹与卡片概览</sub></td>
    <td align="center"><sub>内置 <code>.excalidraw</code> 原生白板</sub></td>
  </tr>
</table>

- HTML 局部嵌入与全屏演示：[docs/HTML_EMBED_AND_SLIDES.md](docs/HTML_EMBED_AND_SLIDES.md)
- 独立科研工作区配置：[docs/RESEARCH.md](docs/RESEARCH.md)
- 架构与文件格式：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [docs/FORMAT.md](docs/FORMAT.md)
- 性能基准（百万字文档 120 Hz 帧耗时）：[docs/PERFORMANCE.md](docs/PERFORMANCE.md)
- 主题与自定义 CSS：[docs/THEMES.md](docs/THEMES.md)
- 本地测试：`cargo test --release -p fdl_core -p paw_cli -p pawmd`、`cargo clippy --workspace --all-targets -- -D warnings`

</details>

## 开源许可与致谢

- 基于 [Quiet (`s1dashu/quiet-md`)](https://github.com/s1dashu/quiet-md) `0.2.3` 二次开发。
- 代码采用 [MIT License](LICENSE) 开源；第三方依赖与字体清单见 [THIRD_PARTY.md](THIRD_PARTY.md)。
- **PawMD** 名称及小熊猫图标为本分支原创；继承自上游的 `assets/icons/` 与 `assets/editor-icons/` 属商业 Nucleo 许可，请勿单独提取或再分发。
