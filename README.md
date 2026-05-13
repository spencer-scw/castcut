# castcut

A terminal UI for post-editing asciinema `.cast` files. Vim-modal keys, snapshot-indexed seek, regex search across the event stream, mark-and-cut editing, and a `:` command palette. Reads and writes both asciicast **v2** and **v3** transparently.

## Install

```sh
cargo install --path .
# or, for a one-off run:
cargo run --release -- path/to/recording.cast
```

CI / no-TTY smoke check:

```sh
castcut --info path/to/recording.cast
```

…prints the header, duration, event counts, snapshot count, average seek time, and a final-frame text dump.

## Quick tour

Open a cast and you get four regions: the **viewport** (a live replay surface), the **timeline** (ruler + event-density strip + chapter markers + mark-in/mark-out brackets + thumbnail indicator), the **status line**, and a hint/command line at the bottom.

### Normal mode

| Key | Action |
|-----|--------|
| `space` | play / pause |
| `←` `→` or `h` `l` | seek by `seek-step` seconds |
| `H` `L` | seek by 5× step |
| `Home` `End` | seek to start / end |
| `[` `]` | set mark-in / mark-out at playhead |
| `x` | clear marks |
| `d` | cut the selection (or whole cast if no marks) |
| `u` / `U` / `Ctrl-R` | undo / redo |
| `,` `.` | halve / double playback speed |
| `=` `1` | reset speed to ×1 |
| `m` | open the chapter-marker prompt at the playhead |
| `<` `>` | jump to previous / next chapter |
| `M` | open the metadata editor |
| `T` | set the cast thumbnail to the current playhead |
| `/` | start a regex search |
| `n` / `N` | next / previous match |
| `Esc` | clear search highlight |
| `:` | open the command palette |
| `q` | quit (refuses if unsaved) |
| `Q` | force-quit, discarding unsaved changes |

### `:` commands

Everything has a command form as well. A few worth knowing:

- `:write [PATH]` (alias `:w`) — save. `~` expands to `$HOME`. Refuses if the parent dir doesn't exist.
- `:write! [PATH]` (`:w!`) — same but `mkdir -p` the parent dir first.
- `:wq` / `:wq!` — write-then-quit.
- `:quit` (`:q`) — refuses if unsaved. `:quit!` (`:q!` or normal-mode `Q`) forces.
- `:cut`, `:speed FACTOR`, `:quantize MAX_GAP` — selection edits.
- `:export PATH` — save the current selection as a standalone cast (state-restore frame is prepended at `t=0` so it plays back identically).
- `:search PATTERN`, `:next`, `:prev`, `:nohl` — same as `/` `n` `N` `Esc`.
- `:marker [LABEL]`, `:rm-marker`, `:chap-next`, `:chap-prev` — chapter marker management.
- `:thumbnail [TIME]`, `:title TEXT`, `:description TEXT`, `:idle SECS` — header edits (all undoable).

In the palette, `Tab` cycles suggestions, `↑`/`↓` walks command history, and the line buffer is a real editor — `←` `→` `Home` `End` `Delete` `Ctrl-W` `Ctrl-U` `Ctrl-K` `Alt-Backspace` all work. Same input affordances apply to `/` search, the chapter-marker prompt, and every field in the metadata modal.

### Metadata modal

`M` (or `:metadata`) opens a centered form covering `title`, `description`, `idle_time_limit`, `width`, `height`, `thumbnail`, `speed`, plus every chapter marker in the file. `↑↓`/`jk` navigates, `e` enters edit mode on a row, `Enter` applies all changes (single undo step), `d` deletes the focused chapter, `Esc` cancels. Validation errors keep the modal open and focus the offending field.

### Status line

Glanceable severity: red `✖` for errors, yellow `⚠` for soft no-ops ("nothing to undo", "no further match"), plain for info. The current playhead/duration, speed multiplier, and active mark times all live here.

## Format support

- **asciicast v2** — flat `width`/`height` header, absolute timestamps.
- **asciicast v3** — nested `term.{cols,rows,type,theme,version}` header, delta intervals between events, plus first-class `m` markers and `x` exit events.

The editor normalizes to absolute timestamps + a flat header in memory; on save it round-trips back to the version the file was loaded as. No user-visible distinction.

## Development

```sh
cargo build       # debug
cargo build --release
cargo test        # 61+ tests across cast/edit/snapshot/search/metadata/command + integration
```

Run the included fixtures:

```sh
cargo run -- fixtures/demo.cast       # v2
cargo run -- fixtures/demo-v3.cast    # v3
cargo run -- fixtures/logs-box-v2.cast  # larger real-world v2 cast
```

## Known issues

- Recordings wider/taller than the visible viewport are truncated top-left — there's no pan yet. See [#2](https://github.com/spencer-scw/castcut/issues/2).

## License

MIT OR Apache-2.0.
