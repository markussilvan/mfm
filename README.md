# mfm

mfm, the Modal File Manager — a two-panel terminal file manager in the spirit
of Midnight Commander, with Vim-like modes, written in Rust with
[Ratatui](https://ratatui.rs).

## Installation

The crate is called `modal-file-manager`; the program it installs is `mfm`:

```
cargo install --path .              # from a Git clone
cargo install modal-file-manager    # from crates.io
```

## Usage

```
cargo run -- [LEFT_DIR] [RIGHT_DIR]
```

Both panels start in the current directory unless directories are given on
the command line or in the configuration file.

## Configuration

mfm reads an optional JSON file. It uses the first of these that exists:

1. `~/.mfm-config.json`
2. `$XDG_CONFIG_HOME/mfm-config.json` (if the variable is set to an absolute path)
3. `~/.config/mfm-config.json`

Every setting is optional:

```json
{
  "left_dir": "~/work",
  "right_dir": "/tmp",
  "confirm_commands": true,
  "confirm_shortcuts": false,
  "commands": {
    "nvim": "!nvim %",
    "size": "!du -sh % | sort -h",
    "work": "cd ~/work"
  },
  "keys": {
    "e": "nvim",
    "F5": "!make",
    "Ctrl-s": "size",
    "x": "rm",
    "d": null
  }
}
```

| Setting             | Meaning                                                                 | Default |
|---------------------|-------------------------------------------------------------------------|---------|
| `left_dir`          | Directory the left panel opens at startup                               | current directory |
| `right_dir`         | Directory the right panel opens at startup                              | same as the left panel |
| `confirm_commands`  | Ask OK/Cancel before `:cp`, `:mv` and `:rm` typed on the command line | `true`  |
| `confirm_shortcuts` | Ask OK/Cancel when a key runs `cp`, `mv` or `rm` (`c`, `m`, `d`, …)      | `true`  |
| `commands`          | Custom commands, see below                                              | none    |
| `keys`              | Key bindings, applied on top of the default keys; see below             | none    |
| `default_keys`      | Start from the [default keys](#keys); `false` starts from an empty keymap | `true`  |

- With a confirmation turned off, `:rm` (or `d`) deletes non-empty directories
  recursively without asking. The "files exist" dialog of a copy or move is
  still shown, since it asks what to do rather than whether to go ahead.
- **Custom commands:** each entry of `commands` defines `:name` as a command
  line, written without the leading `:`. Any arguments are appended, so with
  the example above `:nvim -O` runs `:!nvim % -O`. A definition can run a
  built-in command (`cd …`, `cp -t …`) or a shell command (`!…`), but not
  another custom command, so definitions can't loop. Names may contain
  letters, digits, `-` and `_`.
- **Overriding built-in commands:** a custom command may reuse a built-in
  name. It then replaces the built-in everywhere, including the keys bound to
  it: with `"rm": "!trash-put %"`, both `:rm` and `d` move entries to the
  trash. Inside the definition the name still means the built-in, so
  `"cp": "cp -t ~/backup"` works. `:builtin NAME …` always runs the original.
- **Keys:** every key in normal mode runs a command line, and the
  [default keys](#keys) are just a keymap. Each entry of `keys` binds a key
  to any command line: a built-in command or [action](#actions), a custom
  command (`"e": "nvim"`) or a shell command (`"F5": "!make"`). `null`
  unbinds a key. Key names are a single character (case matters, so `e` and
  `E` differ), `Space`, `Enter`, `Tab`, `Shift-Tab`, `Esc`, `Backspace`,
  `Delete`, `Insert`, `Up`, `Down`, `Left`, `Right`, `PageUp`, `PageDown`,
  `Home`, `End`, `F1`–`F12`, `Ctrl-x` or `Alt-x`. Keys run as shortcuts, so
  `confirm_shortcuts` applies.
- `Ctrl-C` always quits and can't be rebound, so a broken keymap can't lock
  you in. Dialog keys and command-line editing keys are fixed.
- `mfm --default-config` prints the default keymap as a config file to start
  from. The help view (`?`) always shows the keys and commands in effect.
- `~` means your home directory, and other relative paths are relative to the
  directory mfm is started in.
- Directories given on the command line take precedence.
- A configured directory that doesn't exist is reported in the status line,
  and the panel opens in the current directory instead.
- Invalid JSON, an unknown setting, a key or custom command that runs an
  unknown command, or a keymap with no key for `command-mode` stops mfm with
  an error, so typos don't go unnoticed.

## Keys

These are the default keys; each one runs a command or [action](#actions),
and all of them can be changed in the [configuration file](#configuration).

| Key                         | Action                          |
|-----------------------------|---------------------------------|
| `j` / `k`, `↓` / `↑`        | Move selection                  |
| `PgDn` / `PgUp`             | Move by a page                  |
| `g` / `G`, `Home` / `End`   | First / last entry              |
| `Enter`, `l`, `→`           | Enter directory                 |
| `Backspace`, `h`, `←`       | Parent directory                |
| `Tab`                       | Switch active panel             |
| `Space`                     | Mark / unmark entry, move down  |
| `c`                         | Copy to the other panel (`:cp`) |
| `m`                         | Move to the other panel (`:mv`) |
| `d`, `Delete`               | Delete (`:rm`)                  |
| `Esc`                       | Cancel a running copy           |
| `M`                         | Rename many (dialog)            |
| `i`                         | Details of the entries (`:details`) |
| `.`                         | Toggle hidden files             |
| `r`                         | Refresh                         |
| `:`                         | Command mode                    |
| `?`, `F1`                   | Help                            |
| `q`, `Ctrl-C`               | Quit (`Ctrl-C` also cancels a running copy and can't be rebound) |

The `c`, `m`, `d` and `Delete` shortcuts act on the marked entries, or the
selected one if nothing is marked, with the other panel's directory as the
target.

`:cp`, `:mv` and `:rm`, and so these shortcuts, first show a dialog with the
action, source and target. **Cancel** is selected, so a stray `Enter` does
nothing: press `y` to confirm, or switch to OK with `←`/`→`, `Tab` or `h`/`l`
and press `Enter`. `n` or `Esc` cancels. Problems, such as nothing to act on or
a name that is taken, are reported before the dialog opens. The dialogs can be
turned off in the [configuration file](#configuration), separately for typed
commands and for shortcuts.

### Commands

| Command        | Action                                                        |
|----------------|---------------------------------------------------------------|
| `:cd [path]`   | Change the active panel's directory (`~` and relative paths ok) |
| `:cp [PATTERN…] [TARGET]` | Copy entries to the other panel, or to TARGET (a directory, or a new name for one entry); alias `:copy`, see below |
| `:mkdir <name>` | Create a directory in the active panel's directory          |
| `:mv`          | Move the marked entries, or the selected one, to the other panel's directory (in the background like `:cp`, same conflict dialog). Alias `:move` |
| `:mv <name>`   | Rename the marked entry, or the selected one if none is marked. Never overwrites; `sub/name` moves it into `sub`. Aliases `:move`, `:rename` |
| `:mmv [MATCH [TEMPLATE]]` | Open the rename-many dialog, prefilled (alias `:rename-many`) |
| `:rm`          | Delete the marked entries, or the selected one if none are marked. Non-empty directories are deleted recursively; the dialog warns about them |
| `:details`     | Show the details of the marked entries, or the selected one (alias `:info`), see below |
| `:!cmd`       | Run a shell command in the active panel's directory, see below |
| `:!!`          | Repeat the last shell command                                 |
| `:builtin NAME …` | Run a built-in command even if a custom command overrides it |
| `:help`, `:h` | Show the help view                                            |
| `:q`, `:quit`  | Quit                                                          |

### Actions

Actions are the commands behind the default keys. They can be typed like any
command, and are mostly useful in the `keys` setting:

| Action | Default keys | Does |
|--------|--------------|------|
| `cursor-down`, `cursor-up` | `j` `Down`, `k` `Up` | Move the cursor |
| `page-down`, `page-up` | `PageDown`, `PageUp` | Move by a page |
| `first`, `last` | `g` `Home`, `G` `End` | First / last entry |
| `enter` | `l` `Right` `Enter` | Enter the selected directory |
| `parent` | `h` `Left` `Backspace` | Parent directory |
| `switch-panel` | `Tab` `Shift-Tab` | Switch the active panel |
| `toggle-mark` | `Space` | Mark / unmark the entry and move down |
| `toggle-hidden` | `.` | Show / hide hidden files |
| `refresh` | `r` | Re-read the directory |
| `cancel` | `Esc` | Cancel a running copy or move |
| `command-mode [TEXT]` | `:` | Open the command line, pre-filled with TEXT (`"c": "command-mode cp "` brings back a pre-filling `c`) |

In command mode `←`/`→`, `Home`/`End` (`Ctrl-A`/`Ctrl-E`) move the cursor,
`Ctrl-W` deletes a word, `Ctrl-U` deletes to the start of the line, `Esc`
cancels, and `Backspace` on an empty line returns to normal mode.

### Details

`:details` (`i`) shows the properties of the marked entries, or of the selected
one if none are marked (with `..` selected, of the parent directory): name,
location, type, link target, size (also in exact bytes), the number of entries
in a directory, permissions (`-rw-r--r-- (0644)`), owner and group, the
created, modified, accessed and metadata-changed times, and the inode and
hard-link count.

Fields that don't apply show **N/A**: a directory has no size (its direct
entries are counted instead; nothing is computed recursively), and with several
entries marked the view shows how many files and directories they are, their
total size if they're all files, and N/A for the rest. "unavailable" means the
file system doesn't record the field, for example the creation time on some
file systems. `Esc`, `Enter`, `q` or `i` closes the view.

### Shell commands

`:!cmd` runs `cmd` with your shell (`$SHELL -c`, or `/bin/sh`) in the active
panel's directory, like Vim's `:!`. mfm steps aside while it runs, so
interactive programs such as `less` or `vim` work, then waits for `Enter` and
reloads both panels.

- `%` expands to the marked entries, or the selected one if nothing is marked,
  each quoted for the shell: `:!du -sh %`. Write `%%` or `\%` for a literal
  `%`, as in `:!date +%%Y`.
- `$MFM_DIR` and `$MFM_OTHER_DIR` hold the active and the other panel's
  directory: `:!tar czf "$MFM_OTHER_DIR/backup.tgz" %`.
- `:!!` repeats the last command, with `%` expanded for the current selection.
- `Ctrl-C` stops the command, not mfm. A non-zero exit status is shown in the
  status line.

### Copying

`:cp [PATTERN…] [TARGET]` or `:cp [PATTERN…] -t DIR` (or `:copy`; `c` runs
plain `:cp`) copies in the background while you keep browsing. Like the shell's
`cp`, the last argument is the target:

| Command | Copies |
|---------|--------|
| `:cp` | the marked/selected entries to the other panel |
| `:cp ~/backup` | them into `~/backup` (an existing directory) |
| `:cp notes.bak` | the selected entry as `notes.bak` (a new name; works for directories too) |
| `:cp *.txt *.md ~/docs` | the matching entries into `~/docs` |
| `:cp *.txt -t ~/docs` | the same, with an explicit target directory |


- **What:** the marked entries, or the entry under the cursor if nothing is
  marked. Patterns (`*.txt`, `file?.log`, same globs as `:mmv`) pick matching
  entries from the active panel; if entries are marked, they filter the marked
  set. Patterns always need a target (`:cp *.txt` alone is refused rather than
  creating a file called `*.txt`). Quote names with spaces:
  `:cp "my file*.txt" ~/x`. Use `--` before a name that starts with `-`.
- **Where:** the other panel's directory, the TARGET, or `-t DIR` (relative to
  the active panel, `~` works). A TARGET that is an existing directory is
  copied into; anything else is a new name, which needs exactly one source and
  an existing parent directory (`-t` always needs a directory). If the new name
  is taken, the conflict dialog below asks first.
- Directories are copied recursively and merged into existing ones; symlinks are
  copied as links; permissions and modification times are kept.
- If files already exist in the target, a dialog lists them first:
  `o` overwrite all, `s` skip existing, `c`/`Esc` cancel.
- The status line shows progress; `Esc` cancels. Files are written to a
  temporary name and renamed into place, so a cancelled or failed copy never
  leaves a half-written file. Other file commands wait until the copy is done.

### Renaming many entries

`M` (or `:mmv`) opens a dialog that renames the marked entries, or every entry
in the active panel if none are marked. It has three fields (`Tab`/`Shift-Tab`
to switch, `↑`/`↓`/`PgUp`/`PgDn` to scroll the preview):

- **Match** – a glob that selects which of those entries to rename: `*`, `?`,
  `[abc]`, `[a-z]`, `[!x]`. Defaults to `*`.
- **Rename to** – a template for the new name:

  | Token | Meaning |
  |-------|---------|
  | `{name}` | name without the last extension (`a.tar.gz` → `a.tar`) |
  | `{ext}` | extension without the dot |
  | `{file}` | the whole original name |
  | `{n}` | counter, e.g. `1`, `2`, … `10` |
  | `{n:3}` | counter zero-padded to 3 digits: `001` |
  | `{n:0}` | counter padded to the width of the largest number |
  | `{1}`, `{2}`, … | text matched by the 1st, 2nd, … `*` or `?` in Match |
  | `{{`, `}}` | literal braces |

- **Start at** – first counter value (default 1).

Entries are numbered in natural order (`img2` before `img10`). The preview
shows every old → new name; `Enter` renames only when there are no problems
(empty or invalid names, duplicates, or names that already exist). Swaps such as
`a_b` ↔ `b_a` work, and if a rename fails part-way the completed ones are undone.

Example: `:mmv image*.jpg photo_{n:3}.{ext}` turns `image1.jpg`, `image2.jpg`,
`image10.jpg` into `photo_001.jpg`, `photo_002.jpg`, `photo_003.jpg`.
