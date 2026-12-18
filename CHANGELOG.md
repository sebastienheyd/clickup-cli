# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## Unreleased

## [0.1.0] - 2026-12-18

### Added

- `auth login`, `auth status`, `auth token`: personal API token stored in
  `~/.config/clickup-cli/config.toml` (mode 600), or read from
  `CLICKUP_API_KEY` / `CLICKUP_TEAM_ID`.
- `api`: any v2 or v3 request, with `-f`/`-F` fields, `--input` and headers.
- `task view`: details, description, comments as Markdown, with `--replies`,
  `--history` and `--download-images`.
- `task create`, `task update` (description replace or dated append, `--clear`,
  assignees, tags, dependencies and links), `task search`.
- `comment add`: Markdown converted to ClickUp rich text (mentions, task links,
  code blocks, tables), replies with `--reply-to`.
- `member search`, `list view`, `space search`, `space view`.
- `time list` (grouped by list, task and user, with totals) and `time add`.
- `doc view`, `doc create`, `doc edit` (exact replacements, stale-page check,
  raw HTML refused, read-back warnings).
- `task view` shows custom fields, attachments and checklists.
- `task move` (API v3), `task checklist add|check|uncheck|remove`,
  `task time-in-status`.
- `--field "Name=value"` on `task create` and `task update`,
  `--clear-field` on `task update`; `field list`, `tag list`.
- `time start`, `time stop`, `time current`.
- `task delete`: tasks you created, with their subtasks, after confirmation.
- `task attach`: upload files to a task and print the Markdown of each, for
  images in comments.
- `comment edit`, `comment delete`: own top-level comments, within 24 hours.
- `list tasks`, `list update`, `folder view`, `sprint current`.
- `time edit`, `time delete`: own entries, never a running timer.
- `doc write` (replace, append, prepend, rename), `doc delete` (own docs).
- `completion bash|zsh|fish|elvish|powershell`.
- `api --paginate`, and `key[]` fields for arrays.
- Deletions ask for confirmation in a terminal, `--yes` in scripts.
- A `GET` is sent again up to three times after a network error.
- Text output by default, `-o json` for scripts; stable exit codes, including
  6 for a page changed since it was read.
- Prebuilt binaries for Linux (x86_64 and ARM64, static) and macOS (Apple
  Silicon and Intel), attached to each GitHub release, and `install.sh` to
  download, check and install the right one.

[0.1.0]: https://github.com/sebastienheyd/clickup-cli/releases/tag/v0.1.0
