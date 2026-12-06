---
name: pawmd
description: Read, search, edit and organize the user's PawMD notes library (documents, Markdown notes, boards, databases — 数据库, todos and reminders) with the `paw` command line tool. Use it whenever a task touches the user's notes or knowledge base — "my notes", "my library", "PawMD", 笔记, 笔记库, 文档库, 知识库, 周报, 会议纪要, 待办, 提醒, 数据库 — to find or summarize something in them, write a new note, update or reorganize existing ones, collect or schedule todos and reminders, query or fill a data table, or draw a diagram on a board. Edit the library through `paw`, not by writing its files directly.
---

# PawMD: the user's notes library

PawMD keeps notes as plain files in the folders the user opened in it:
`.xml` documents, `.md` notes, `.excalidraw` boards and `.sqlite` 数据库. The
user edits them in the app; you work on the same files with `paw`, which
keeps them valid, rewrites links when a document moves, keeps every replaced
text as a version, and refuses to overwrite a change made since you read.

## First: is `paw` there?

Run `paw version`. If it is not found, it ships inside the PawMD app:

- **macOS**: ask the user to click Settings › Agent › Install Command (设置 › Agent › 安装命令行工具) in
  PawMD (it links `paw` into `~/.local/bin`), or do it yourself:
  `mkdir -p ~/.local/bin && ln -sf /Applications/PawMD.app/Contents/MacOS/paw ~/.local/bin/paw`
  (the app may be in `~/Applications` instead). If `~/.local/bin` is not on
  the PATH, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.zshrc` (or the
  user's shell profile) and call `~/.local/bin/paw` until a new shell.
- **Windows**: the installer puts `paw.exe` on the user's PATH (open a new
  terminal); otherwise it is in the install folder beside `pawmd.exe`,
  `%LOCALAPPDATA%\Programs\PawMD\` by default.
- **Linux**: `bin/paw` in the `.tar.gz` package; the AppImage runs it when
  called through a link named `paw` (`ln -sf /path/to/pawmd-*.AppImage ~/.local/bin/paw`).
- No PawMD, or an app without `paw` in it: ask the user to install or build
  the latest PawMD release and open it once.

Then `paw ls` lists the folders the app has open: you are set.

## Commands

```
paw ls [FOLDER] [-r] [--kind doc|md|board|table]   what is there (no folder: the top folders)
paw find WORDS… [--in FOLDER]        documents holding every word, with matching blocks and refs
paw outline DOC                      headings with refs and sizes: read this before a long document
paw read DOC#REF --section           one section (refs look like #3~k7f2); the whole: paw read DOC
paw blocks DOC --kind todo --undone  blocks by kind, text, state
paw todos [--status overdue|today|upcoming|pending|done]   cross-document todos & reminders
paw todo add DOC TEXT [--due TIME] | paw todo done DOC#REF
paw remind set DOC#REF --at TIME | snooze DOC#REF --for 15m
paw new TITLE [--in FOLDER] --md '…' a new document from Markdown (--kind md|board|table)
paw insert DOC --end-of HEADING --md '…'   add to a section (or --after REF, --start, --end)
paw replace DOC#REF --section --md '…'     rewrite a block or a heading's section
paw set DOC#REF --text '…' | --done  change one block
paw run script.js                    a JavaScript script against `lib`: many steps, one transaction
paw folders add PATH                 put a folder in the app's sidebar (where it is); folders remove NAME
paw open DOC#REF                     show the user a document in the app, at that block
```

Paths start at a top folder's name (`PawMD Notes/工作/周报`, extension optional);
a title only one document has works too. New content is Markdown;
`[[path or title]]` links another document. Reads print the document's
**rev**: pass it back with `--expect-rev REV` when you write. Every write
takes `--dry-run`. Use `paw run` instead of many commands when the steps
do not need your judgement in between.

**数据库.** Rows have ids (`r12`); values are text as the app shows them and
are written as if pasted.

```
paw table 书单                                      tables, views, fields and rows
paw table 书单 --view 在读 --where '评分 >= 8' --sort 评分:desc --fields 书名,评分
paw table 书单 --group 状态 --stats --as md         grouped, with each column's 统计
paw table add 书单 --set 书名=三体 --set 状态=在读
paw table update 书单 --where '状态 = 想读' --set 状态=在读 --dry-run
paw table delete 书单 r12
paw table field add 书单 评分 --type rating          fields, views, tables: paw help table
```

For everything else (the script API, conditions and date ranges, boards,
history, imports) read `references/guide.md` next to this file, or run
`paw guide`; `paw help COMMAND` shows one command.

## Working in someone's library

These are the user's own notes; they may have the app open while you work.

- Read before you write: `outline`, then only the sections you need.
- Prefer adding over rewriting. Do not delete, move, rename, restore or
  rewrite whole sections of existing documents unless the user asked for it.
- For a change across several documents, or a large one, run it with
  `--dry-run` first and show the user the diff when it is not clearly what they asked.
- Put new documents where the user said; if they did not say, where related
  documents are, and tell them where.
- After writing, tell the user what changed: the paths, and what was added or changed.
- If you got it wrong, undo it: `paw history DOC`, then `paw restore DOC 1`.
- On `stale_ref`, `stale_rev` or `conflict` the document changed since you read
  it (the user may be typing in it): read it again and redo the edit; never force it.
- Never write the library's files directly, and leave its `.pawmd/` folder alone.
