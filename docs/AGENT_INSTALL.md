# Installing PawMD for an AI agent

These instructions are for an AI coding agent (Claude Code, Codex, Cursor, or another)
that a user asked to "install the PawMD skill and CLI". Follow the steps in
order and use the section for the agent you are. Ask the user before changing
their shell profile.

PawMD is a local-first notes app with desktop stickies and timed reminders. Its
documents are plain `.md` and `.xml` files on the user's computer, and the `paw`
command reads and writes them. The `pawmd` skill teaches you to use `paw` and
`paw mcp`. Install both: the skill does nothing without the command.

## 1. Find or install the `paw` command

Check first:

```sh
paw --version
```

If it prints `paw <version>`, go to step 2. Otherwise the command ships
inside the PawMD app:

- **macOS:** the app is at `/Applications/PawMD.app`. Ask the user to open
  PawMD and click **Settings › Agent › Install Command**
  (设置 › Agent › 安装命令行工具), or link it yourself (no administrator password needed):

  ```sh
  mkdir -p ~/.local/bin
  ln -sf /Applications/PawMD.app/Contents/MacOS/paw ~/.local/bin/paw
  ```

  If `~/.local/bin` is not on `PATH`, ask the user before adding
  `export PATH="$HOME/.local/bin:$PATH"` to `~/.zprofile` (or their shell's
  profile), and use `~/.local/bin/paw` in the meantime.
- **Windows:** the installer puts `paw` on the user's `PATH`; open a new
  terminal. It is also next to `pawmd.exe` in the install folder.
- **Linux:** `paw` is in the package's `bin/` folder, beside `pawmd`.
  Link it into a folder on `PATH`, e.g. `ln -sf <package>/bin/paw ~/.local/bin/paw`.

If PawMD is not installed, tell the user to install it from
https://github.com/cx994/pawmd and open it once, then continue.

## 2. Install the skill

The skill lives in this repository at `skills/pawmd/`. Install it with the
[skills](https://github.com/vercel-labs/skills) CLI (needs Node.js 22.20 or
later). The flags below install for the user (`-g`) without questions (`-y`);
without `-y` it stops to ask, and without `-g` it installs into the current
folder only.

### Claude Code

```sh
npx skills add cx994/pawmd -g -a claude-code -y
```

This puts the skill in `~/.claude/skills/pawmd/`.

### Codex

```sh
npx skills add cx994/pawmd -g -a codex -y
```

This puts the skill in `~/.agents/skills/pawmd/`.

### Other agents

```sh
npx skills add cx994/pawmd -g -y
```

Add `-a <agent>` for your agent if the skills CLI knows it
(`npx skills add --help` lists them). Without Node.js, copy the folder
`skills/pawmd/` from this repository into your agent's skills folder.

## 3. Optional: MCP server

For clients that speak MCP (Claude Code, Codex, Cursor, etc.), configure:

```json
{
  "command": "paw",
  "args": ["mcp"]
}
```

## 4. Check

```sh
paw --version
paw ls
paw todos --status today
```

`paw ls` lists the folders PawMD has open. If it says there are none,
the user can name the folder their notes are in and `paw folders add PATH`
puts it in PawMD's sidebar. Then tell the user it is installed, and that a
new session picks up the skill.
