# mfm

Mape's File Manager — a two-panel terminal file manager in the spirit of
Midnight Commander, written in Rust with [Ratatui](https://ratatui.rs).

## Usage

```
cargo run -- [LEFT_DIR] [RIGHT_DIR]
```

Both panels start in the current directory unless directories are given.

## Keys

| Key                         | Action                          |
|-----------------------------|---------------------------------|
| `j` / `k`, `↓` / `↑`        | Move selection                  |
| `PgDn` / `PgUp`             | Move by a page                  |
| `g` / `G`, `Home` / `End`   | First / last entry              |
| `Enter`, `l`, `→`           | Enter directory                 |
| `Backspace`, `h`, `←`       | Parent directory                |
| `Tab`                       | Switch active panel             |
| `Space`                     | Mark / unmark entry, move down  |
| `Delete`                    | Same as `:rm`                   |
| `m`                         | Rename: opens `:mv `            |
| `.`                         | Toggle hidden files             |
| `r`                         | Refresh                         |
| `:`                         | Command mode                    |
| `q`, `Ctrl-C`               | Quit                            |

### Commands

| Command        | Action                                                        |
|----------------|---------------------------------------------------------------|
| `:cd [path]`   | Change the active panel's directory (`~` and relative paths ok) |
| `:mkdir <name>` | Create a directory in the active panel's directory          |
| `:mv <name>`   | Rename the marked entry, or the selected one if none is marked. Never overwrites; `sub/name` moves it into `sub` |
| `:rm`          | Delete the marked entries, or the selected one if none are marked. Non-empty directories ask for confirmation (`y`/`n`) |
| `:q`, `:quit`  | Quit                                                          |

In command mode `←`/`→`, `Home`/`End` (`Ctrl-A`/`Ctrl-E`) move the cursor,
`Ctrl-W` deletes a word, `Ctrl-U` deletes to the start of the line, `Esc`
cancels, and `Backspace` on an empty line returns to normal mode.
