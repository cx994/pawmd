//! 更新日志: after an update, a quiet card at the foot of the sidebar lists
//! what this version changed, once. The notes are compiled in (no network);
//! a new library (first launch) never sees it.
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::prelude::*;
use gpui::{div, linear_color_stop, linear_gradient, px, relative, AnyElement, ClickEvent, FontWeight, ScrollHandle, Window, App};

use crate::design::{Button, ButtonSize, Card};
use crate::theme::Theme;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 0.1.11's first note; a library moved this launch says it with its counts instead.
const REAL_FOLDERS: &str = "文档库改为真实文件夹，以标题命名，和侧栏一致";

/// Each version's notes: (version, [(中文, English)]). Only the running
/// version's are shown; a version without notes shows nothing.
const NOTES: &[(&str, &[(&str, &str)])] = &[
    ("0.2.18", &[
        ("待办与提醒升级完整批量闭环：修复折叠标题内待办跳转失败与面板写回清空编辑器 Ctrl+Z 撤销栈的问题；新增删除父待办原位保留子任务（「删父保子」及无损撤销），待办页与桌面分类卡支持 Ctrl/Shift 多选、批量完成/重开/推迟/删除及跨笔记删除影响预览", "Upgraded Todos & Reminders with a complete batch workflow: fixed jumping into folded headings and preserved the live editor's 500-step Undo stack during panel write-backs; added subtask-preserving parent deletion with lossless undo, plus Ctrl/Shift multi-select, batch complete/reopen/snooze/delete, and cross-note delete impact previews in Todos and desktop category cards."),
        ("代码块支持行数限高内部滚动与快捷跳出：代码块右上角新增限高菜单（不限高 / 8 行 / 15 行 / 25 行，支持 1–35 行），长代码可在块内独立滚动并保留一键全文复制，按 Ctrl+Enter 直接跳出至下方段落", "Added per-code-block max-row height caps (1–35 rows via the top-right rows menu) with internal vertical scrolling, full-text copy, and Ctrl+Enter / Cmd+Enter to jump out below the block."),
        ("新增按月倒序实验日志：侧栏顶部「今日日志」与快捷键 Alt+J 一键打开或创建 Journal/YYYY-MM.md（自动兼容已有 日记/ 目录），按日期倒序插入或定位今日 ## YYYY-MM-DD 小节", "Added monthly reverse-chronological journals: click Today's Log in the sidebar or press Alt+J (Option+J) to open or create Journal/YYYY-MM.md and jump to or prepend today's ## YYYY-MM-DD section."),
        ("新增光标处单步可撤销笔记模板与密钥防泄漏拦截：支持 /模板 斜杠命令与右键插入 4 套内置科研/工作模板及库级自定义模板（一次 Ctrl+Z 整组撤回），保存自定义模板前自动拦截 API Key、Token 与私钥泄漏", "Added cursor-level single-step undoable Note Templates (/template and right-click Insert → Template…) with 4 built-in research/work templates, per-library custom templates, and pre-save credential leak interception."),
        ("新增 Windows 原生附件缩略图、离线文本抽取与 paw CLI/MCP 扩展：Windows 附件卡片支持系统 Shell 缩略图与无缩略图文档前 4 行摘录预览，内核零新依赖离线解析 DOCX/XLSX/PPTX/ODF/CSV/PDF，paw 与 MCP 同步新增 todo delete、log、templates 与 attachments 命令", "Added native Windows Shell attachment thumbnails, 4-line text excerpt previews, zero-new-dependency offline extraction for DOCX/XLSX/PPTX/ODF/CSV/PDF, and matching `paw` CLI/MCP commands (`todo delete`, `log`, `templates`, `attachments`)."),
    ]),
    ("0.2.17", &[
        ("HTML 多选区默认合并至单个卡片展示：在选区弹窗中一次选择多个区域时默认合并为单外框、单标题栏展示（不再出现多个重复边框），同时保留「拆分多块 / 并排双列」可选切换，交互书签侧栏自动拆分为可逐个跳转的置顶书签", "Merged multi-picked HTML regions into a single card by default (one frame and header instead of repeated borders), while keeping Separate Cards and 2 Columns as optional layouts and splitting merged selectors into individual pinned bookmarks in interactive mode."),
        ("演示模式（F5）与文档编辑/阅读/交互模式全面支持 HTML 自由调整大小：演示模式新增右边缘/底边/右下角拖拽缩放（双击重置）并同步记住尺寸；编辑与交互模式拖拽缩放不再强制退出交互，顶层支持向页边距扩宽，高度上限提升至 2000px", "Added free HTML embed resizing across presentation mode (F5) and document edit/reading/interactive modes: drag right edge, bottom bar, or corner (double-click to reset) with persisted sizes, uninterrupted resizing during interactive WebView2 mode, wide margin bleed, and up to 2000px height."),
        ("新增本地文件超链接功能：支持斜杠命令 /文件链接、右键「插入 → 文件链接」、Ctrl+K 链接面板「选择文件」按钮及粘贴本地文件路径自动生成文件超链接；悬停卡片新增打开文件、在文件管理器中显示与复制路径", "Added local file hyperlinks via /file-link, right-click Insert → File link, a Choose file button in the Ctrl+K link panel, and automatic conversion when pasting local file paths, with Open File, Reveal in Explorer/Finder, and Copy Path in the link hover card."),
        ("编辑/阅读模式与演示模式新增 Ctrl + 鼠标滚轮缩放：编辑模式按单格滚轮平滑缩放正文字号并自动避让画板/图片查看器/弹窗，演示模式支持 60%–200% 整页等比缩放、底部百分比重置按钮与 Ctrl+0 快捷重置", "Added Ctrl + mouse wheel zooming in both editor/reading mode and presentation mode (60%–200% slide scaling with HUD reset badge and Ctrl+0 reset), cleanly yielding to boards, image lightbox, and modals."),
    ]),
    ("0.2.16", &[
        ("演示模式新增左上角固定 1 级标题栏：页首 1 级标题自动提升至舞台左上角避免正文重复，正文中间 1 级标题与跨页章节同步显示，无 1 级标题时自动以文档标题兜底", "Pinned the active level-1 heading in the top-left corner during fullscreen presentation: promotes leading H1s without duplicating them, syncs mid-slide and inherited section H1s across slides, and falls back to the document title before any H1."),
        ("演示模式支持收起与展开内容：初始沿用原文档折叠状态且不改动源文件，支持标题、嵌套列表/待办/段落、代码块、高亮块、引用与 HTML 嵌入卡片单块收起展开，并新增底部「收起内容 / 展开内容」按钮与快捷键 C", "Added collapsible content in presentation mode: initializes from the document's fold state without mutating it, supports collapsing headings, nested lists/todos/paragraphs, code blocks, callouts, quotes, and HTML embeds individually, plus a Collapse/Expand button and shortcut C."),
    ]),
    ("0.2.15", &[
        ("优化 HTML 交互模式书签侧栏：进入交互默认收起侧栏直接满宽展示整页，侧栏开关移至卡片标题栏最左侧并在侧栏顶部新增收起按钮；修复演示模式点击侧栏按钮误退出交互的问题，并精简书签列表行样式与目录标签", "Polished the interactive HTML Bookmarks sidebar: starts collapsed by default for full-width viewing, moves the sidebar toggle to the top-left with an in-sidebar collapse button, fixes presentation-mode clicks closing interactive view, and streamlines bookmark rows and outline labels."),
    ]),
    ("0.2.14", &[
        ("演示模式新增荧光笔、标注笔与橡皮擦（快捷键 V/H/P/E）：支持 5 色独立记忆、3 档粗细、按页撤销与清空，笔迹锚定幻灯片内容坐标并随页面滚动保持对齐", "Added Highlighter, Pen, and Eraser tools in presentation mode (shortcuts V/H/P/E) with 5 remembered colors, 3 widths, per-slide undo/clear, and slide-anchored coordinates that stay aligned while scrolling."),
        ("演示模式新增右侧可折叠「演示笔记」抽屉（快捷键 N）：按页快速记录要点与待办（Enter 添加、Shift+Enter 换行），支持一键复制 Markdown 或按页分组写回原文档末尾（支持单步撤销），退出前自动提醒未保存笔记", "Added a collapsible Slide Notes drawer in presentation mode (shortcut N) to jot down per-slide bullets and todos, copy as Markdown, or append grouped by slide into the source document (with single-step undo and unsaved-note exit guard)."),
        ("重构 HTML 嵌入选区与交互模式逻辑：静态预览继续定格所选区域，进入交互模式后完整保留整页 HTML 信息并自动滚动定位到选区；新增可折叠两段式「书签」侧栏（聚合本笔记同文件所有已选区域 + 自动提取结构目录），支持无脚本锚点跳转与一键设回静态封面", "Refined HTML embed region semantics: static previews stay pinned to the selected region while interactive mode now keeps the full HTML page intact and scrolls directly to the bookmark, adding a collapsible two-section Bookmarks sidebar (pinned note regions + auto-extracted outline) with zero-JS fragment jumps and one-click Pin as Cover."),
    ]),
    ("0.2.13", &[
        ("Markdown 笔记新增双图并排与分栏持久化：支持拖图并排、/分栏 与 HTML 选区并排双列，以 <!-- paw:columns --> 注释标记保存并在外部 Markdown 编辑器中优雅退化为竖排", "Added persistent side-by-side images and columns in Markdown notes via drag-beside, /columns, and 2-column HTML region picking, serialized with <!-- paw:columns --> comments that degrade cleanly in external Markdown editors."),
        ("支持引用源目录本地 HTML 文件：/html 弹窗可切换「创建库内副本 / 引用源目录文件」，外链 HTML 保持严格无脚本隔离沙箱，卡片提供「引用」标记及刷新原文件、打开原文件、定位文件夹与一键转为库内副本；图片与 HTML 块支持右键直接打开源文件、定位目录与复制路径", "Added linked source-directory HTML embeds via /html (Copy into Library vs Link Original File) with the strict no-script sandbox, Linked badge, and card actions (Reload, Open Original, Reveal in Folder, Copy into Library); right-clicking any image or HTML block now opens the source file, reveals its folder, or copies its path."),
        ("Ctrl+C / Ctrl+V 粘贴本地图片或 HTML 文件（含资源管理器复制与复制路径文本）时自动弹窗询问「创建副本」或「引用原文件」；剪贴板截图继续直接存入库内，不打断原有流程", "Pasting local image or HTML files via Ctrl+C / Ctrl+V (from Explorer/Finder or copied path text) now prompts whether to Create Copy or Link Original, while clipboard screenshots continue saving directly into .assets/."),
    ]),
    ("0.2.12", &[
        ("新增引用本地图片（/引用图片 或右键「插入 → 引用图片」）：以 file:// 原地引用磁盘原图而不复制到库内，支持批量多选；选中图片工具栏支持一键打开原图、定位原图目录、刷新更新后的原图预览，以及一键转为库内副本", "Added linked local images (/ref-image or right-click Insert → Linked image) referencing original files on disk via file:// without duplicating them into .assets/; the image toolbar now offers Open Original, Reveal in Folder, Reload Original, and Copy into Library."),
        ("HTML 嵌入升级多区域展示与自由缩放画框：卡片新增「+ 添加区域」，选区弹窗支持「+ 加入列表」一次挑选同一 HTML 中的多个区域（支持纵向逐块或并排双列）；拖曳卡片右边缘、底边或右下角可自由调整宽/高（双击重置）", "Upgraded HTML embeds with multi-region batch picking (+ Region on cards, + Add to List queue with Stack or 2-Column layout) and free width/height/corner resizing with double-click reset."),
        ("从正式版移除测试性的独立科研模式入口与窗口，保持主界面与设置精简", "Removed the experimental standalone Research Mode entry and window from release builds to keep the workspace focused."),
    ]),
    ("0.2.11", &[
        ("新增科研工作区（设置 → Agent → 打开科研，或运行 pawmd --research）：在独立窗口按课题核对判断依据、修订历史与本地任务回执，并支持开启隔离的课题 Markdown 笔记与待办空间", "Added the standalone Research Workspace (Settings → Agent → Open Research or `pawmd --research`) to review case judgements, revision history, and local task receipts with an isolated case Markdown desk."),
        ("待办升级为分类与子任务树体系：支持块级 #标签 分类、多层级子任务树，以及按分类独立贴出的桌面卡片与贴边胶囊（「全部 / 今日」一键切换）", "Upgraded todos with block-level #tag categories, hierarchical subtask trees, and independent category desktop cards and edge capsules with an All / Today quick switcher."),
        ("支持文档快捷插入本地文件夹链接：可通过 /folder、Ctrl+K、拖放或粘贴插入本地目录路径，悬停预览路径并一键在系统文件管理器中打开", "Added local folder links via /folder, Ctrl+K, drag-and-drop, or paste with hover path preview and one-click open in the system file manager."),
        ("默认配色切换为 Claude Soft 柔和暖灰主题，同时完善自定义主题删除/恢复以及跨平台等宽字体回退", "Switched the default palette to the warm-stone Claude Soft theme, and refined custom theme delete/restore and cross-platform monospace font fallbacks."),
    ]),
    ("0.2.10", &[
        ("自动检测 Windows Edge WebView2 运行时：缺少组件时在文档、选区工具与全屏演示中明确提示并提供安装入口与「重新检测」，未安装时仍可查看与放映已保存的静态预览", "Automatically detects Microsoft Edge WebView2 Runtime on Windows, showing an install link and Check again action when missing while still displaying and presenting saved static snapshots."),
        ("新增可移植文档包（.pawmd.html）：通过「下载 → 可移植文档包」将笔记正文、库内图片、完整 HTML 附件与静态预览打包为单文件，双击可用浏览器离线查看，在 PawMD 中打开即可导入为可编辑副本", "Added Portable Note (.pawmd.html) via Download → Portable Note, bundling the note, library images, complete HTML attachments, and static snapshots into one file that opens offline in any browser or imports as an editable copy in PawMD."),
    ]),
    ("0.2.9", &[
        ("支持通过 /html 嵌入自包含本地 HTML 页面（≤ 16 MiB），可按整页、粘贴源码或点选局部元素嵌入，并可复用同一份文件展示多个图表", "Embed self-contained local HTML pages (up to 16 MiB) via /html from files, pasted source, or picked page regions, reusing one file across multiple figures."),
        ("嵌入块默认以静态预览展示，Windows 下通过 WebView2 按需激活原位交互；默认禁用脚本，允许脚本需按文件内容哈希显式授权并限制网络与本地访问", "HTML embeds render as cached static previews with on-demand in-place WebView2 interaction on Windows; scripts stay disabled by default and require content-hash confirmation with network and local access blocked."),
        ("新增 /slide 自定义演示分页线与全屏放映：支持 F5 从头播放、Shift+F5 从当前页播放、方向键翻页，按 Esc 分层退出交互与演示并恢复原位置", "Added /slide custom slide breaks and fullscreen presentation: press F5 to present from the start or Shift+F5 from the current slide, navigate with arrow keys, and press Esc to leave interaction before exiting back to your place."),
    ]),
    ("0.2.8", &[
        ("搜索结果显示文件夹路径，按 Esc 回到原处继续写", "Search results show folder paths. Press Esc to resume writing where you left off."),
        ("窄窗口里，长路径自动折叠，选区工具栏更紧凑，宽设置项分行显示", "In narrow windows, long paths collapse, selection tools take less space and wide settings wrap."),
        ("添加待办前可以核对或取消提醒时间，保存失败时保留输入", "Check or dismiss a detected reminder before adding a task. Your text stays if saving fails."),
        ("便签自动切换单栏或双栏，菜单中的删除操作更醒目", "Sticky notes adapt to one or two columns. Delete actions stand out in menus."),
        ("新版开始指南不再添加未完成的示例待办", "The new getting started guides leave your open tasks list clear."),
    ]),
    ("0.2.7", &[
        ("全新多胶囊架构：支持同时创建多个独立便签胶囊（总览胶囊 + 任意多个独立便签胶囊），可跨屏独立停靠左/右边缘或自由悬浮，同边自动防重叠排布；桌面便签点「—」一键折叠为独立胶囊，浮层右上角 `+` 号或便签管理页随时新建/添加", "Multi-capsule architecture: run the Master overview capsule alongside any number of independent Note capsules docked to any screen edge or floating freely with automatic non-overlapping edge stacking; fold any desktop sticky card into its own capsule or create/add new ones from the `+` button and Stickies view"),
        ("极致紧凑胶囊形态：取消原有 208px 中间展开轨道，贴边态缩至 8×44px 极窄微胶囊（悬停平滑探出至 11×44px，不遮挡窗口滚动条），悬浮态精简为 148×28px 单行胶囊并彻底修复文本截断成 `…` 的问题；总览浮层整合「待办 / 便签 / 速记」三标签", "Compact capsule design: retired the 208px intermediate rail, slimmed edge tabs to 8×44px (peeking smoothly to 11×44px on hover without blocking scrollbars), refined floating pills to 148×28px with full title room (eliminating `…` truncation), and unified Todos / Stickies / Quick Note tabs in the Master flyout"),
        ("零卡顿丝滑展开与收起：改用单共享常驻预热浮层窗口（固定 360×408 画布 + SW_HIDE/SW_SHOWNOACTIVATE 复用，零悬停重建与零 ResizeBuffers），配合 150ms 指数减速展开与 115ms 可中断加速回弹动效；移除 Windows HTCAPTION 模态拖拽与 UI 线程 sync_all 落盘，实现 120Hz 跟手直拖", "Zero-stutter smooth expand & retract: switched to a warm persistent shared preview window (fixed 360×408 swapchain reused via SW_HIDE/SW_SHOWNOACTIVATE with zero hover rebuilds or ResizeBuffers stalls), paired with 150ms ease-out enter and 115ms interruptible retract motion, plus 120Hz direct pointer dragging and background-debounced preference saves"),
    ]),
    ("0.2.6", &[
        ("重构便签三层模型：保留默认「便签/」目录（含子文件夹）的同时，任意文件夹的笔记均可通过「加入便签」开关或拖到侧栏「便签」行原地收录，独立于桌面贴纸；移出便签夹默认保留收录并支持撤销", "Redesigned Stickies with a three-layer model: keep the default Sticky Notes folder (including subfolders) while letting any note in any folder join Stickies in place via the Add to Stickies switch or sidebar drag, decoupled from desktop pinning, with undoable retain-on-move"),
        ("新增 `#` 行内标签与标签页：正文输入 `#` 触发拼音/模糊补全与嵌套 `#a/b` 标签，兼容只读 YAML frontmatter `tags`，支持侧栏「标签」树状浏览、多标签 AND/OR 筛选、搜索 `#tag` 过滤以及便签/待办标签筛选", "Added inline #tags and a dedicated Tags view: typing # triggers fuzzy/pinyin autocomplete with nested #a/b tags and read-only YAML frontmatter tags, plus a hierarchical Tags browser, multi-tag AND/OR filtering, #tag search, and tag filters in Stickies and Todos"),
        ("增强 Alt+Q 速记、胶囊与 CLI/MCP：Alt+Q 支持切换速记目标与 Ctrl/⌘+Enter 新建独立便签，胶囊支持从便签库添加，`paw` CLI 与 MCP 新增 `stickies` / `sticky`、`tags` / `tagged` 及 `find --tag`", "Upgraded Quick Capture, Capsule, and CLI/MCP: Alt+Q switches targets and creates standalone stickies with Ctrl/⌘+Enter, the capsule adds from your stickies library, and `paw` CLI/MCP add `stickies`/`sticky`, `tags`/`tagged`, and `find --tag`"),
    ]),
    ("0.2.5", &[
        ("统一待办、速记与提醒反馈闭环：勾选完成、推迟与清除提醒支持 Toast 撤销；Alt+Q 在胶囊隐藏时自动降级提示，待办快速添加命中其他筛选时可一键跳转查看", "Unified feedback & Undo across todos, quick capture, and reminders: completing, snoozing, or clearing shows an Undo toast, Alt+Q falls back cleanly when the capsule is hidden, and out-of-filter quick-adds offer one-click Jump"),
        ("强提醒弹窗安全语义：关闭窗口或按 Esc 默认推迟 15 分钟（「全部忽略」保留为显式按钮），支持全键盘 Tab / Enter 推迟，并按是否逾期区分警示色", "Safer reminder alerts: closing the window or pressing Esc snoozes all alerts by 15 minutes (explicit Dismiss stays available), snooze controls are keyboard-accessible, and header tone distinguishes overdue vs due-now"),
        ("待办页、便签页、胶囊与速记框全面对齐设计系统：统一页头（侧栏收起可展开）、键盘焦点显现悬停操作、复选框与分段纳入键盘导航、收敛状态色与术语图标并精简冗余「逾期」筛选", "Aligned Todos, Stickies, Capsule, and Quick Capture with the design system: shared page headers with sidebar opener, focus-visible hover actions, keyboard-navigable checkboxes and segments, unified status tone and terminology, and removal of the redundant Overdue filter"),
    ]),
    ("0.2.4", &[
        ("开放自定义 Markdown 主题 CSS（支持编辑、复制、打开主题目录），新增并默认启用「陶土 / Clay」主题", "Custom CSS document themes are now enabled (Edit CSS, Duplicate, Open Folder) with the new Clay theme as default"),
        ("桌面便签总览失焦/折叠自动丝滑收回，新增副屏多显示器切换（「所在屏幕 / 移动到屏幕」）", "Desktop sticky overview auto-retracts smoothly on blur/fold, with multi-monitor display switching for capsule and sticky cards"),
        ("新增「自动删除空行」开关（粘贴与保存自动清理空白段落，保留代码块空行）及「编辑 / 文档菜单 › 清理空行」", "New Auto-remove empty lines setting (on paste & save, preserving code blocks) plus one-click Remove Empty Lines in Edit and document menus"),
        ("新文档默认改为 Markdown (.md)，明确区分富文本文档 (.xml)，在 .md 中解锁高亮块与公式", "New notes now default to Markdown (.md) with clearer labels vs Rich Document (.xml), and Callouts & Formulas work in .md files"),
        ("侧栏隐藏重复的「便签/」目录行（保留顶部便签入口），移除云同步并更新关于与 Agent 配置", "Hide duplicate Sticky Notes folder from sidebar tree, remove cloud sync, and update About & Agent (CLI / Skill / MCP) for PawMD"),
    ]),
    ("0.2.0", &[
        ("侧栏按顶层文件夹分组，文件夹页就是起点；标题栏按钮重新排列", "The sidebar groups your top-level folders, each folder's page is where you start, and the header buttons are rearranged"),
        ("数据库正式开放：从新建菜单、/ 菜单或 CSV 新建", "Databases are here: make one from the New menu, the / menu or a CSV file"),
        ("「…」菜单里新增专注模式、打字机模式和段落聚焦", "Focus Mode, Typewriter Mode and Paragraph Focus in the … menu"),
        ("「显示」› 放大 / 缩小只缩放正文，正文字号可以自定义", "View › Zoom In / Out scale the note's text only; Text size takes a custom size"),
        ("命令行工具 paw 和设置 › Agent，让 AI Agent 读写文档库", "The paw command-line tool and Settings › Agent let AI agents work in your library"),
        ("深色模式更清晰，可以在「显示」菜单里切换", "Clearer dark mode, switched from the View menu"),
        ("全新的菜单、按钮、滚动条和图标", "New menus, buttons, scrollbars and icons"),
        ("回收站可以设置几天后自动删除", "Choose how many days the Trash keeps deleted pages"),
        ("页面和文件夹可以移到另一个顶层文件夹；收藏并入置顶", "Move pages and folders into another top-level folder; Favorites fold into Pinned"),
        ("Windows 和 Linux 上粘贴保留格式；快捷键可以清除", "Pasting keeps formatting on Windows and Linux; any shortcut can be cleared"),
        ("导入思源笔记；子文档、窗口保持在最前、中英文自动空格", "Import from SiYuan; child pages, Keep Window on Top, spaces between Chinese and English"),
    ]),
    ("0.1.14", &[
        ("查找替换支持正则表达式", "Find and replace supports regular expressions"),
        ("Obsidian 的 [[双链]] 可以点击打开对应的笔记", "Obsidian [[wikilinks]] open the note they point to"),
        ("新增土耳其语界面，阿拉伯语从右往左排版", "Turkish interface; Arabic lays out right to left"),
        ("设置里可以选择界面字体和文档字体", "Choose the interface and document fonts in Settings"),
        ("文档字体可选霞鹜文楷和朱雀仿宋，选中时才下载；画板的手写字体也在第一次用到时下载", "LXGW WenKai and Zhuque Fangsong can be the document font, downloaded when you pick them; the board's handwriting font downloads the first time a board needs it"),
        ("字体列表按类别分组，可以搜索，悬停即预览，支持收藏和最近使用", "Font lists are grouped by kind, searchable, preview on hover, and keep favorites and recent picks"),
        ("设置 › 文档库可以清理没有笔记用到的图片和文件", "Settings › Documents clears out images and files no note uses"),
        ("新增「退格键回到标题」开关（设置 › 通用）", "New setting: Backspace returns to title (Settings › General)"),
        ("文档很多时搜索不再卡顿，批量删除和清空回收站更快", "Search keeps up with large libraries; deleting many notes and emptying the Trash are faster"),
        ("Windows 和 Linux：复制为 Markdown 改为 Ctrl+Shift+M", "Windows and Linux: Copy as Markdown is now Ctrl+Shift+M"),
        ("「…」菜单直接列出全部选项，阅读模式和显示引用列表改为开关", "The … menu lists every item directly; Reading mode and Show references are switches"),
        ("画板支持触控板双指缩放；窗口变窄时收起的侧栏，放宽后自动展开", "Pinch to zoom boards on a trackpad; a sidebar hidden by a narrow window comes back when it widens"),
        ("修复切换文档卡顿、代码块折叠不保存、画板选背景色时崩溃和深色模式下按钮看不清", "Fix lag when switching documents, code block folds not saving, a crash in the board's background picker, and hard-to-read buttons in dark mode"),
    ]),
    ("0.1.13", &[
        ("画板：在文档里插入，或直接打开 .excalidraw 文件", "Boards: add one to a note, or open .excalidraw files"),
        ("版本历史：「…」›「版本历史」查看以前保存的版本", "Version history: … › Version history shows earlier saves"),
        ("新增法语和阿拉伯语界面", "French and Arabic interfaces"),
        ("复制为 Markdown（⌘⇧C），侧栏可复制文件路径", "Copy as Markdown (⌘⇧C); copy a file's path from the sidebar"),
        ("设置 › 文档库可以更换文档库文件夹", "Settings › Documents can switch to another library folder"),
        ("从网页或飞书粘贴的图片会存进文档库，不再因链接过期失效", "Pasted web images are saved into the library, so they never expire"),
        ("大图页面更省内存，导入和删除在后台进行，侧栏滚动更顺", "Less memory on picture-heavy pages, imports and deletes in the background, smoother sidebar"),
    ]),
    ("0.1.12", &[
        ("把文件或「本机文件」直接拖进侧栏的文件夹或两行之间", "Drag files, or Files on this computer, into a sidebar folder or between rows"),
        ("拖入时整个页面都是放置区，导入前先确认", "The whole page is a drop target; importing into the sidebar asks first"),
        ("主页卡片改为连续圆角，悬停时有一圈灰色描边", "Home cards have squircle corners and a grey ring on hover"),
        ("主页和文件夹页的「…」可以在文件管理器中打开所在文件夹", "The … menu on Home and folder pages opens the folder in your file manager"),
        ("面包屑从「我的文档」开始，窄窗口时自动收起", "Breadcrumbs start at My documents and fold in a narrow window"),
        ("窗口最小宽度给文档区留足空间，全屏时侧栏不透明", "The window keeps room for the note; the sidebar is solid in full screen"),
        ("修复在文件夹里新建文档时可能卡死", "Fix a hang when creating a document in a folder"),
    ]),
    ("0.1.11", &[
        (REAL_FOLDERS, "The library is now real folders named by title, matching the sidebar"),
        ("全新的首次启动，可从 Obsidian、Typora 等导入笔记", "A new first launch that can bring notes from Obsidian, Typora and more"),
        ("「打开」就地编辑 Markdown，「导入」复制进文档库", "Open edits Markdown in place; Import copies into the library"),
        ("新增日语、西班牙语和韩语界面", "Japanese, Spanish, and Korean interfaces"),
        ("可设置网页搜索、链接浏览器、窗口背景和界面字号", "Set the web search site, link browser, window background, and interface size"),
        ("文档回到上次的阅读位置", "Documents reopen where you left off"),
        ("Markdown 支持块级公式和全角标点，表格列宽按内容调整", "Markdown: display math and full-width punctuation; table columns fit their content"),
        ("导入 Obsidian 的图片嵌入和 callout 提示块", "Import Obsidian picture embeds and callouts"),
        ("「打开上次使用的文档」快捷键可以修改", "The Open Last Document shortcut can be changed"),
        ("文档列表跨启动缓存，启动更快", "Faster launch: the document list is cached between launches"),
        ("新增原样粘贴（⌘⇧V / Ctrl+Shift+V）", "Paste as written (Cmd+Shift+V / Ctrl+Shift+V)"),
        ("图片更省内存，Markdown 内嵌图片可正常显示", "Pictures use less memory; images embedded in Markdown show"),
        ("代码块可横向滚动，拖选到边缘时自动滚动", "Code blocks scroll sideways; drag-selecting scrolls at the edge"),
        ("修复页面跳动、换行处光标、截图粘贴、输入框按词移动和 PDF 扩展名", "Fix page jumps, the caret at wrapped lines, pasting screenshots, moving by word in text fields, and the PDF file extension"),
        ("Windows：显卡设备丢失后不再崩溃", "Windows: no crash when the graphics device is lost"),
        ("更新只从官方地址经 HTTPS 下载", "Updates download only from the official site over HTTPS"),
    ]),
    ("0.1.10", &[
        ("Linux AppImage 支持应用内检查、下载并重启更新", "Check, download, and restart to update the Linux AppImage in the app"),
        ("新建菜单可选择文档、Markdown 或文件夹，快捷新建支持记住上次类型", "Choose Document, Markdown, or Folder from the New menu; quick creation can remember your last choice"),
        ("宽表格新增可拖动的横向滚动条", "Drag the horizontal scrollbar to navigate wide tables"),
        ("Markdown 表格支持按列对齐，并在保存时保留对齐方式", "Align Markdown table columns and preserve alignment when saving"),
        ("长输入框跟随光标滚动，修复链接等内容超出后看不到光标的问题", "Long input fields scroll with the caret, including link fields"),
        ("调整文件夹按钮对齐，改善新建文件夹后的命名体验", "Align folder buttons and improve naming newly created folders"),
    ]),
    ("0.1.9", &[
        ("macOS：修复 ⌘Q 无法退出的问题，保留退出前的保存检查", "macOS: fix Cmd+Q not quitting, while keeping save checks before exit"),
        ("Windows：修复关闭、最大化和最小化按钮无响应的问题", "Windows: fix unresponsive close, maximize, and minimize buttons"),
        ("修复带背景色的文字选中后看不到选区的问题", "Keep text selection visible over highlight colors"),
    ]),
    ("0.1.8", &[
        ("直接打开并编辑本机 Markdown 文件，导入时保留 .md 格式，支持导入文件夹和拖入文件", "Edit local Markdown files in place, keep imported files as .md, and import folders or drag files in"),
        ("首次启动按系统语言选择中文或英文，保留手动选择的语言", "Choose a supported system language on first launch and keep your manual language choice"),
        ("新增多级文件夹，支持创建、重命名、拖动整理和文件操作撤销", "Organize notes in nested folders: create, rename, drag to move, and undo file operations"),
        ("减少图片、文档预览和渲染缓存的内存占用", "Reduce memory used by images, document previews, and rendering caches"),
        ("调整表格列宽后保持页面位置，不再跳页", "Keep the page in place after resizing table columns"),
        ("Windows：移除侧栏重复的首页按钮", "Windows: remove the duplicate Home button in the sidebar"),
    ]),
    ("0.1.7", &[
        ("退出时检查所有窗口的保存状态，保存冲突支持重新载入和另存副本", "Check every window before quitting; reload or save a copy when saving fails"),
        ("退出时无法保存的内容会保留为恢复副本，下次启动恢复", "Preserve unsaved work as recovery copies when quitting and restore it on next launch"),
        ("Markdown 导出保留行内附件的链接和文件", "Markdown exports include inline attachment links and files"),
        ("导出限制本地文件的读取范围和大小，写盘失败时更可靠", "Safer local-file exports and more reliable handling of write failures"),
        ("Windows：修复小狼毫退格多删字符、回车多换行", "Windows: fix extra deletion and newlines when using the Weasel input method"),
    ]),
    ("0.1.6", &[
        ("点击空白或切回窗口后可以继续输入，回到应用时更流畅", "Keep typing after clicking blank space or returning to a window; faster library refresh"),
        ("宽表格可延伸至页边，竖向滚动不再带动表格横移", "Wide tables use the page margins and stay still during vertical scrolling"),
        ("持续输入时也会及时保存，输入时隐藏块手柄", "Save regularly during continuous typing and hide block handles while writing"),
        ("macOS：全局快速笔记默认快捷键改为 ⌥ Space", "macOS: the default global quick-note shortcut is now Option+Space"),
        ("Windows：支持粘贴截图和图片文件、导出 PDF 和打印，修复按词删除", "Windows: paste screenshots and image files, export PDF and print, and delete words correctly"),
    ]),
    ("0.1.5", &[
        ("应用更名为 PawMD", "The app is now called PawMD"),
        ("首页新增批量管理：创建副本、移动、删除", "Manage several documents at once from Home: duplicate, move, delete"),
        ("回收站可以一键清空", "Empty the Trash in one step"),
        ("插入菜单的图标可以用方向键移动", "Arrow keys move through the insert menu's icons"),
        ("删除全部文档后不再自动新建空文档", "Deleting every document no longer creates an empty one"),
        ("Windows：快捷键显示为 Ctrl / Alt，启动失败时会提示并记录日志", "Windows: shortcuts read Ctrl / Alt, and a failed launch explains itself and leaves a log"),
    ]),
];

static PENDING: AtomicBool = AtomicBool::new(false);
/// The library just moved to real folders: (documents, folders), until the card is closed.
static MIGRATED: std::sync::Mutex<Option<(usize, usize)>> = std::sync::Mutex::new(None);

/// The library was moved to real folders this launch: say so on the card.
pub fn migrated(r: &crate::store::MigrationReport) { *MIGRATED.lock().unwrap() = Some((r.docs, r.folders)); }

fn notes() -> Option<&'static [(&'static str, &'static str)]> { NOTES.iter().find(|(v, _)| *v == VERSION).map(|(_, n)| *n) }

/// At launch, once preferences and themes are loaded: a library that existed
/// before this launch and was last opened by an older version gets the card.
/// Records this version either way, so it shows only once.
pub fn startup(existed: bool) {
    let mut p = crate::settings::prefs();
    if p.seen_version == VERSION { return }
    let upgraded = existed && (p.seen_version.is_empty() || crate::update::newer(VERSION, &p.seen_version));
    PENDING.store(upgraded && notes().is_some(), Ordering::Relaxed);
    p.seen_version = VERSION.into();
    if let Err(e) = crate::settings::save(&p) { log::warn!("changelog: {e:#}"); }
}

/// The card, while it has not been closed: this version's notes, and the
/// move to real folders when it happened this launch.
pub fn card(on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Option<AnyElement> {
    // the site's live demo is not an update anyone installed
    if cfg!(target_family = "wasm") { return None }
    let notes = notes().filter(|_| PENDING.load(Ordering::Relaxed));
    let moved = *MIGRATED.lock().unwrap();
    if notes.is_none() && moved.is_none() { return None }
    let title: String = if notes.is_some() { crate::localized_format!("已更新到 {}", "Updated to {}", VERSION) } else { crate::settings::tr("文档库已改为真实文件夹", "Your library now uses real folders").into() };
    // the notes are the card's body: in the dark `muted-foreground` (#a3a3a3, about 6:1 on the card)
    // rather than the caption grey, which sank to 3.7:1 there
    let body = if crate::theme::dark() { crate::design::color::muted_foreground() } else { Theme::text_caption() };
    let line = |text: String| div().w_full().min_w_0().flex().gap(px(6.)).text_size(px(12.)).line_height(px(18.)).text_color(body)
        .child(div().flex_none().child("·")).child(div().flex_1().min_w_0().child(text));
    // Padding, not margin: the scroll area's extent leaves a child's margin
    // out, so scrolled to the end the last line lost its bottom 6pt.
    let mut list = div().pt(px(6.)).w_full().min_w_0().flex().flex_col().gap(px(4.));
    if let Some((docs, folders)) = moved {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let lang = crate::settings::lang();
        let text = if cfg!(target_os = "macos") {
            crate::settings::localized(lang, "文档库改为真实文件夹：访达里看到的就是侧栏，文件以标题命名（{docs} 篇文档、{folders} 个文件夹）",
                || format!("文档库改为真实文件夹：访达里看到的就是侧栏，文件以标题命名（{docs} 篇文档、{folders} 个文件夹）"),
                || format!("The library now uses real folders: Finder shows what the sidebar shows, files named by title ({docs} document{}, {folders} folder{})", s(docs), s(folders)))
        } else if cfg!(target_os = "windows") {
            crate::settings::localized(lang, "文档库改为真实文件夹：文件资源管理器里看到的就是侧栏，文件以标题命名（{docs} 篇文档、{folders} 个文件夹）",
                || format!("文档库改为真实文件夹：文件资源管理器里看到的就是侧栏，文件以标题命名（{docs} 篇文档、{folders} 个文件夹）"),
                || format!("The library now uses real folders: File Explorer shows what the sidebar shows, files named by title ({docs} document{}, {folders} folder{})", s(docs), s(folders)))
        } else {
            crate::settings::localized(lang, "文档库改为真实文件夹：文件管理器里看到的就是侧栏，文件以标题命名（{docs} 篇文档、{folders} 个文件夹）",
                || format!("文档库改为真实文件夹：文件管理器里看到的就是侧栏，文件以标题命名（{docs} 篇文档、{folders} 个文件夹）"),
                || format!("The library now uses real folders: your file manager shows what the sidebar shows, files named by title ({docs} document{}, {folders} folder{})", s(docs), s(folders)))
        };
        list = list.child(line(text));
    }
    for &(zh, en) in notes.unwrap_or_default() {
        if moved.is_some() && zh == REAL_FOLDERS { continue }
        list = list.child(line(crate::settings::tr(zh, en).into()));
    }
    // The list's scroll position, kept between frames: the fade below shows while more is under it.
    thread_local! { static SCROLL: ScrollHandle = ScrollHandle::new(); }
    let scroll = SCROLL.with(|h| h.clone());
    let more = scroll.max_offset().y > px(0.5) && scroll.offset().y > -scroll.max_offset().y + px(0.5);
    let face = crate::design::color::card();
    // A card; at most half the sidebar, a longer list scrolls inside it.
    Some(Card::new("changelog").flex_none().max_h(relative(0.5)).min_w_0().overflow_hidden().mx(px(crate::sidebar::SB_X - 4.)).mb(px(2.)).pl(px(12.)).pr(px(6.)).pt(px(8.)).pb(px(10.))
        .child(div().flex_none().w_full().min_w_0().flex().items_center().justify_between()
            .child(div().text_size(px(13.)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(Button::ghost("changelog-close").icon("x").sized(ButtonSize::Xs)
                .on_click(move |e, w, cx| { PENDING.store(false, Ordering::Relaxed); *MIGRATED.lock().unwrap() = None; on_close(e, w, cx); })))
        .child(div().relative().flex_1().min_h_0().flex().flex_col()
            .child(crate::design::scroll::make_room(div().id("changelog-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll), "changelog-list", 0.).child(list).child(crate::design::scroll::bar("changelog-list", &scroll, 0.)))
            // A line cut by the card's bottom edge fades out instead; gone once the list is at its end.
            .when(more, |d| d.child(div().absolute().left_0().right_0().bottom_0().h(px(24.))
                .bg(linear_gradient(180., linear_color_stop(face.opacity(0.), 0.), linear_color_stop(face, 1.))))))
        .into_any_element())
}
