# clickup-cli

A command-line client for [ClickUp](https://clickup.com), in the spirit of
GitHub's `gh` and GitLab's `glab`: task-oriented subcommands with compact text
output, `-o json` for scripts, and `clickup-cli api` for everything else.

It is a single binary, with no runtime to install besides the system C library,
meant for people, shell scripts and AI agents alike: nothing to load before
the first call, short answers, and stable exit codes. The binary is named
`clickup-cli`, as `clickup` is already the name of ClickUp's desktop app on
Linux.

Comments and descriptions are written in Markdown. Comments are converted to
ClickUp's rich text, so mentions (`[@Jane Roe](#user_mention#123456)`), links to
other tasks, code blocks and tables render as they do in the ClickUp UI. When a
task is read, its comments are converted back to Markdown.

## Install

### Install script

On Linux (x86_64, ARM64) and macOS (Apple Silicon, Intel):

```sh
curl -fsSL https://raw.githubusercontent.com/sebastienheyd/clickup-cli/main/install.sh | sh
```

The script picks the archive for your system, checks it against the release's
`SHA256SUMS`, and installs the binary to `~/.local/bin`, telling you if that
directory is not in your `PATH`. Run it again to upgrade. Options, passed after
`sh -s --`:

```sh
curl -fsSL https://raw.githubusercontent.com/sebastienheyd/clickup-cli/main/install.sh \
  | sh -s -- --version v0.1.0 --dir /usr/local/bin
```

`--version` and `--dir` can also be set with `CLICKUP_CLI_VERSION` and
`CLICKUP_CLI_INSTALL_DIR`. A directory you cannot write to, such as
`/usr/local/bin`, needs `sudo sh` instead of `sh`.

### Prebuilt binary, by hand

Each [release](https://github.com/sebastienheyd/clickup-cli/releases) ships an
archive per platform, with a `SHA256SUMS` file:

| Platform | Target |
|----------|--------|
| Linux x86_64 (static, any distribution) | `x86_64-unknown-linux-musl` |
| Linux ARM64 (static, any distribution) | `aarch64-unknown-linux-musl` |
| macOS Apple Silicon | `aarch64-apple-darwin` |
| macOS Intel | `x86_64-apple-darwin` |

```sh
target=x86_64-unknown-linux-musl   # pick yours from the table above
curl -fsSL "https://github.com/sebastienheyd/clickup-cli/releases/latest/download/clickup-cli-$target.tar.gz" | tar xz
mkdir -p ~/.local/bin
install -m 755 "clickup-cli-$target/clickup-cli" ~/.local/bin/
```

`~/.local/bin` must be in your `PATH`. On macOS, an archive downloaded with a
browser is quarantined and the binary is blocked at first launch, as it is not
signed: `xattr -d com.apple.quarantine ~/.local/bin/clickup-cli` lifts it.
Downloading with `curl`, as above, avoids this.

### From source

Requires a Rust toolchain, 1.88 or later:

```sh
cargo install --git https://github.com/sebastienheyd/clickup-cli --locked
```

From a clone of the repository: `cargo install --path . --locked` (or
`make install`). The binary goes to `~/.cargo/bin`, which must be in your
`PATH`.

### Shell completion

`clickup-cli completion bash|zsh|fish > <your completion dir>`.

## Authentication

Create a personal API token in ClickUp (*Settings → Apps → API Token*, it starts
with `pk_`), then:

```sh
clickup-cli auth login            # prompts for the token, then for the workspace
clickup-cli auth status
```

The token is never accepted as a command-line argument. For scripts, pipe it:
`printf '%s' "$TOKEN" | clickup-cli auth login --stdin --team 1234567`.

The configuration lives in `~/.config/clickup-cli/config.toml` (mode 600,
`$XDG_CONFIG_HOME` respected). Environment variables take precedence over it:

| Variable | Meaning |
|----------|---------|
| `CLICKUP_API_KEY` | API token |
| `CLICKUP_TEAM_ID` | Workspace id |

`clickup-cli auth token` prints the token, for scripts that call the API themselves.

## Commands

Tasks are given by internal id (`86abc1234`), custom id (`PROJ-123`, case
ignored) or URL. Long texts are read with `--body <text>`, `--body-file <file>`,
or `--body-file -` for stdin.

| Command | What it does | Example |
|---------|--------------|---------|
| `task view` | Details, description and comments as Markdown | `clickup-cli task view PROJ-123 --comments 5` |
| `task create` | Create a task, assigned to you by default | `clickup-cli task create --list 901200000001 --name "Fix the VAT rounding" --body-file -` |
| `task update` | Fields, description, assignees, tags, relations | `clickup-cli task update PROJ-123 --status "in review" --points 3` |
| `task search` | API filters, then words in names, ids and descriptions | `clickup-cli task search invoice --mine --todo` |
| `task move` | Move a task to another list | `clickup-cli task move PROJ-123 --list 901200000002` |
| `task checklist` | Add, check, uncheck and remove checklist items | `clickup-cli task checklist check PROJ-123 "Tests pass"` |
| `task time-in-status` | Time spent in each status | `clickup-cli task time-in-status PROJ-123` |
| `task delete` | Delete a task you created, with its subtasks | `clickup-cli task delete PROJ-123 --yes` |
| `task attach` | Attach files; prints the Markdown to paste in a comment | `clickup-cli task attach PROJ-123 screenshot.png` |
| `comment add` | Comment or reply, in Markdown | `clickup-cli comment add PROJ-123 --body-file - <<'EOF'` |
| `comment edit` | Replace the text of one of your comments | `clickup-cli comment edit PROJ-123 90000000001 --body "Fixed."` |
| `comment delete` | Delete one of your comments | `clickup-cli comment delete PROJ-123 90000000001 --yes` |
| `member search` | Find a member and their mention syntax | `clickup-cli member search "jane roe"` |
| `list view` | Statuses in order, space tags, description | `clickup-cli list view 901200000001` |
| `list tasks` | Tasks of a list, with their subtasks | `clickup-cli list tasks 901200000001 --mine --status "to do"` |
| `list update` | Replace or append to a list description | `clickup-cli list update 901200000001 --append "Owner: Jane"` |
| `field list` | Custom fields of a list, with their options | `clickup-cli field list 901200000001` |
| `tag list` | Tags of a space | `clickup-cli tag list 90120000009` |
| `folder view` | Lists of a folder, with dates and task counts | `clickup-cli folder view 90120000020` |
| `sprint current` | The list of a sprint folder whose dates include today | `clickup-cli sprint current 90120000020 -o json \| jq -r .id` |
| `space search` | Find a space by name or id | `clickup-cli space search engineering` |
| `space view` | Folders, lists and docs of a space | `clickup-cli space view 90120000009` |
| `time list` | Time entries grouped by list, task and user | `clickup-cli time list --start 2026-12-01` |
| `time add` | Book time on a task | `clickup-cli time add PROJ-123 --hours 1.5 --description "Review"` |
| `time start` / `stop` / `current` | The ClickUp timer | `clickup-cli time start PROJ-123 --description "Review"` |
| `time edit` | Change one of your time entries | `clickup-cli time edit 4500000000001 --hours 0.75` |
| `time delete` | Delete one of your time entries | `clickup-cli time delete 4500000000001 --yes` |
| `doc view` | Page tree, or one page's Markdown | `clickup-cli doc view 2abc-123 --page 2abc-456` |
| `doc create` | New doc, page or sub-page | `clickup-cli doc create --space 90120000009 --name Notes --body-file notes.md` |
| `doc edit` | Exact text replacements in a page | `clickup-cli doc edit 2abc-123 2abc-456 --edits-file edits.json` |
| `doc write` | Write a whole page (replace, append, prepend), rename it | `clickup-cli doc write 2abc-123 2abc-456 --append --body-file log.md` |
| `doc delete` | Delete a doc you created (to the Trash) | `clickup-cli doc delete 2abc-123 --yes` |
| `api` | Any API request | `clickup-cli api task/86abc1234 -f include_markdown_description=true` |
| `completion` | Shell completion script | `clickup-cli completion bash > ~/.local/share/bash-completion/completions/clickup-cli` |

`clickup-cli <command> --help` describes every option, with examples.

### Description edits

`task update --body` replaces the description and prints the previous one on
stderr, so it can be restored. `task update --append` adds a dated section
(`**Edit (YYYY-MM-DD):** …`) below the current description instead.

`--clear due|start|points|estimate` empties a field. `--tag`, `--waiting-on`,
`--blocking` and `--link` replace the current values of their kind.

`list update` works the same way for list descriptions.

### Custom fields

`task create` and `task update` take `--field "Name=value"` (repeatable);
`task update --clear-field Name` empties one. The name is matched without
case, accents or emoji. Values follow the field type: text, number, `yes`/`no`,
a date, an option name for a drop-down, comma-separated names for labels or
users. Every value is checked before anything is written. `task view` shows the
fields that have a value, the attachments and the checklists.

### Images in comments

A comment can show images that are attachments of its task. `task attach`
uploads them and prints `![name](url)`, ready to paste:

```sh
md=$(clickup-cli task attach PROJ-123 screenshot.png -o json | jq -r '.[0].markdown')
clickup-cli comment add PROJ-123 --body "The error: $md"
```

### Changing and deleting

The commands that change or delete something have guardrails:

- `comment edit` and `comment delete` only touch your own top-level comments,
  within 24 hours of their creation (`CLICKUP_COMMENT_EDIT_WINDOW_HOURS`, `0`
  disables them). An edited comment can keep its own images, not add new ones.
- `time edit` and `time delete` only touch your own entries, never a running
  timer. `time edit` always sends start, end and duration together.
- `task delete` only deletes a task you created; its subtasks go with it, and
  both can be restored from the Trash.
- `doc delete` only deletes a doc you created; it goes to the Trash.
- The previous text, or what was deleted, is printed so it can be restored.
- Deletions ask for confirmation in a terminal; scripts pass `--yes`, without
  which they fail with exit code 2.

### Sprints

`sprint current` takes a folder id, a folder URL (`.../v/f/<folder>/<space>`)
or `CLICKUP_SPRINT_FOLDER`, and returns the list whose start and due dates
include today (exit code 4 if there is none).

### Doc edits

`doc edit` reads the page, applies the replacements of a JSON file in order,
then writes the whole page back:

```json
[{ "old_str": "- [ ] Deploy", "new_str": "- [x] Deploy" }]
```

Each `old_str` must occur exactly once, or nothing is written. Pass the
`date_updated` printed by `doc view --page` as `--expected-date-updated` to
refuse the edit if someone changed the page in the meantime (exit code 6).
`--dry-run` only checks the replacements. Pages holding raw
HTML are refused: ClickUp escapes it once more at each write. After the write,
lines that ClickUp's Markdown import rewrote are reported on stderr.

### `clickup-cli api`

```sh
clickup-cli api user
clickup-cli api -X PUT task/86abc1234 -F points=3
clickup-cli api v3/workspaces/:team/docs
clickup-cli api -X POST task/86abc1234/comment --input body.json
```

Paths are relative to `/api/v2`, or to `/api/v3` when they start with `v3/`.
`:team` is replaced by the workspace id. `-f key=value` sends a string, `-F`
a typed value (`true`, `false`, `null`, numbers, `@file`); for `GET` and
`DELETE` they become query parameters, otherwise a JSON body. `-f 'key[]=a'
-f 'key[]=b'` builds an array; a key given twice without `[]` is refused. The
response is printed as JSON, even on an HTTP error.

`--paginate` follows the pages of a `GET` (`page=N` in v2, `cursor` in v3, up
to 100 pages) and prints one object whose first array holds every item.

A `GET` that fails on a network error is sent up to three more times (a
timeout is not); a write is never sent twice.

## Output

Text output is compact and meant to be read by people and agents. `-o json`
prints the ClickUp objects, with a few computed fields (for instance the
Markdown of each comment in `task view`), for `jq`:

```sh
clickup-cli task view PROJ-123 -o json | jq -r '.comments[-1].markdown'
```

A search that finds nothing prints nothing (or `[]`), with a note on stderr,
and exits with 0.

Workspace members and the current user are cached for one hour in
`~/.cache/clickup-cli`; `--refresh` reloads them.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | API or internal error |
| 2 | Usage error |
| 3 | Not authenticated, or token rejected |
| 4 | Not found |
| 5 | Rate limited |
| 6 | Changed since read (`doc edit --expected-date-updated`) |

A rate-limited request is retried once when the limit resets within a minute.

## Coming from clickup-mcp

[clickup-mcp](https://github.com/sebastienheyd/clickup-mcp) is an MCP server for
the same needs. Its tools map to these commands:

| MCP tool | Command |
|----------|---------|
| `getTaskById` | `task view` |
| `createTask` | `task create` |
| `updateTask` | `task update` |
| `searchTasks` | `task search`, `list tasks` |
| `addComment` | `comment add` (images: `task attach` first) |
| `editComment` | `comment edit` |
| `deleteComment` | `comment delete` |
| `findMemberByName` | `member search` |
| `getListInfo` | `list view` |
| `updateListInfo` | `list update` |
| `searchSpaces` | `space search`, `space view` |
| `getTimeEntries` | `time list` |
| `createTimeEntry` | `time add` |
| `updateTimeEntry` | `time edit` |
| `deleteTimeEntry` | `time delete` |
| `readDocument` | `doc view` |
| `createDocumentOrPage` | `doc create` |
| `editDocumentPage` | `doc edit` |
| `updateDocumentPage` | `doc write` |
| `deleteDocument` | `doc delete` |
| anything else | `api` |

## Development

```sh
make build
make test     # cargo test
make lint     # cargo fmt --check and cargo clippy -D warnings
```

Tests never call the real API: commands run against a fake transport that
records requests. The rich-text conversion is checked against fixtures whose
expected outputs come from clickup-mcp's TypeScript code: to add a case, write
its input under `tests/fixtures/richtext` and run
`tests/fixtures/generate/generate.ts` (see its header).

### Releasing

1. Set the new version in `Cargo.toml` and run `cargo build` to update
   `Cargo.lock`.
2. In `CHANGELOG.md`, move the entries of `## Unreleased` under a new
   `## [X.Y.Z] - YYYY-MM-DD` heading, and add its link at the bottom
   (`[X.Y.Z]: https://github.com/sebastienheyd/clickup-cli/releases/tag/vX.Y.Z`):
   this section becomes the release notes.
3. Commit, then tag and push: `git tag vX.Y.Z && git push origin main vX.Y.Z`.

The `Release` workflow builds the four archives and publishes the release. It
refuses a tag that does not match the version in `Cargo.toml`. Run it by hand
from the Actions tab to check the builds without publishing anything.

## License

MIT. The rich-text conversion is ported from clickup-mcp (MIT, Marco Pfeiffer).
