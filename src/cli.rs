//! Command line definitions (clap).

use crate::output::OutputFormat;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "clickup-cli",
    version,
    about = "Work with ClickUp from the command line",
    long_about = "Work with ClickUp from the command line.\n\n\
        Authenticate once with `clickup-cli auth login`, or set CLICKUP_API_KEY and CLICKUP_TEAM_ID.\n\
        Text output is compact; use `-o json` for the ClickUp JSON objects.",
    after_help = "Exit codes: 0 success, 1 API or internal error, 2 usage error, 3 not authenticated, \
        4 not found, 5 rate limited, 6 changed since read (conflict)."
)]
pub struct Cli {
    /// Output format: compact text, or the ClickUp JSON objects.
    #[arg(short = 'o', long, value_enum, global = true, default_value_t = OutputFormat::Text)]
    pub output: OutputFormat,

    /// Reload cached data (workspace members, current user) from the API.
    #[arg(long, global = true)]
    pub refresh: bool,

    #[command(subcommand)]
    pub command: Command,
}

// Parsed once per process: the size of the variants does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Log in, show the authentication status or print the token.
    #[command(subcommand)]
    Auth(AuthCommand),
    /// Send any request to the ClickUp API.
    Api(ApiCommand),
    /// View, create, update, search, move and delete tasks; files, checklists.
    #[command(subcommand)]
    Task(TaskCommand),
    /// Add, edit and delete task comments.
    #[command(subcommand)]
    Comment(CommentCommand),
    /// Find workspace members.
    #[command(subcommand)]
    Member(MemberCommand),
    /// Show a list, its tasks, or update its description.
    #[command(subcommand)]
    List(ListCommand),
    /// Find spaces and show their folders, lists and docs.
    #[command(subcommand)]
    Space(SpaceCommand),
    /// List, book, edit and delete time entries; start and stop the timer.
    #[command(subcommand)]
    Time(TimeCommand),
    /// Read, create, edit and delete docs and their pages.
    #[command(subcommand)]
    Doc(DocCommand),
    /// Show a folder and its lists.
    #[command(subcommand)]
    Folder(FolderCommand),
    /// Find the current sprint of a sprint folder.
    #[command(subcommand)]
    Sprint(SprintCommand),
    /// List the custom fields of a list.
    #[command(subcommand)]
    Field(FieldCommand),
    /// List the tags of a space.
    #[command(subcommand)]
    Tag(TagCommand),
    /// Print the shell completion script.
    #[command(
        after_help = "Examples:\n  clickup-cli completion bash > ~/.local/share/bash-completion/completions/clickup-cli\n  \
        clickup-cli completion zsh > ~/.zfunc/_clickup-cli"
    )]
    Completion {
        /// Shell to complete.
        shell: clap_complete::Shell,
    },
}

/// Task fields shared by `task create` and `task update`.
#[derive(Debug, Args, Clone, Default)]
pub struct TaskFields {
    /// Status name, as shown by `clickup-cli list view`.
    #[arg(long)]
    pub status: Option<String>,
    /// Priority: urgent, high, normal or low.
    #[arg(long)]
    pub priority: Option<String>,
    /// Due date: YYYY-MM-DD or "YYYY-MM-DD HH:MM" (local time).
    #[arg(long, value_name = "DATE")]
    pub due: Option<String>,
    /// Start date: YYYY-MM-DD or "YYYY-MM-DD HH:MM" (local time).
    #[arg(long, value_name = "DATE")]
    pub start: Option<String>,
    /// Time estimate, e.g. 2h30, 90m, 1.5h.
    #[arg(long, value_name = "DURATION")]
    pub estimate: Option<String>,
    /// Sprint points (the workspace scale is checked by ClickUp).
    #[arg(long)]
    pub points: Option<String>,
    /// Tag (repeatable); on update, the given tags replace the current ones.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// Parent task (id, custom id or URL): makes the task a subtask.
    #[arg(long, value_name = "TASK")]
    pub parent: Option<String>,
    /// Custom field, by name or id (repeatable): "Name=value". See `clickup-cli field list`.
    #[arg(long = "field", value_name = "NAME=VALUE")]
    pub custom_fields: Vec<String>,
}

/// A long text: inline, or from a file (`-` for stdin).
#[derive(Debug, Args, Clone, Default)]
pub struct BodyArgs {
    /// Text in Markdown.
    #[arg(long, conflicts_with = "body_file")]
    pub body: Option<String>,
    /// Read the Markdown text from a file, or from stdin with `-`.
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    /// Show a task: details, description and comments as Markdown.
    #[command(after_help = "TASK is an id (86abc1234), a custom id (PROJ-123) or a task URL.\n\
        Examples:\n  clickup-cli task view PROJ-123\n  clickup-cli task view PROJ-123 --comments 3\n  \
        clickup-cli task view PROJ-123 -o json | jq -r '.comments[-1].markdown'")]
    View {
        /// Task id, custom id or URL.
        task: String,
        /// Only the N most recent comments.
        #[arg(long, value_name = "N", conflicts_with = "no_comments")]
        comments: Option<usize>,
        /// Do not load the comments.
        #[arg(long)]
        no_comments: bool,
        /// Also load the replies of comment threads (one request per thread, 30 threads at most).
        #[arg(long)]
        replies: bool,
        /// Also show the status history, in date order with the comments.
        #[arg(long)]
        history: bool,
        /// Download the images into DIR and link the local files.
        #[arg(long, value_name = "DIR")]
        download_images: Option<PathBuf>,
    },
    /// Attach files to a task; prints the Markdown to paste in a comment.
    #[command(after_help = "Example:\n  clickup-cli task attach PROJ-123 screenshot.png\n  \
        md=$(clickup-cli task attach PROJ-123 shot.png -o json | jq -r '.[0].markdown')\n  \
        clickup-cli comment add PROJ-123 --body \"The error: $md\"\n\n\
        Every file is checked before the first upload: a missing or empty file attaches nothing.")]
    Attach {
        /// Task id, custom id or URL.
        task: String,
        /// Files to attach, in order.
        #[arg(required = true, value_name = "FILE")]
        files: Vec<PathBuf>,
    },
    /// Delete a task you created, with its subtasks (it goes to the Trash).
    #[command(after_help = "The task, its list and its number of subtasks are shown before the deletion.\n\
        Example:\n  clickup-cli task delete PROJ-123 --yes")]
    Delete {
        /// Task id, custom id or URL.
        task: String,
        /// Do not ask for confirmation (required without a terminal).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Create a task in a list (assigned to you unless --assignee is given).
    #[command(
        after_help = "Example:\n  clickup-cli task create --list 901200000001 --name \"Fix the VAT rounding\" \\\n    \
        --status \"to do\" --body-file - <<'EOF'\n  The VAT amount is rounded to the euro.\n  EOF"
    )]
    Create {
        /// List id or list URL.
        #[arg(long, value_name = "LIST")]
        list: String,
        /// Task name.
        #[arg(long)]
        name: String,
        #[command(flatten)]
        body: BodyArgs,
        #[command(flatten)]
        fields: TaskFields,
        /// Assignee user id (repeatable); default: you.
        #[arg(long = "assignee", value_name = "USER_ID")]
        assignees: Vec<u64>,
    },
    /// Update a task: fields, description, assignees, tags and relations.
    #[command(after_help = "Examples:\n  clickup-cli task update PROJ-123 --status \"in review\"\n  \
        clickup-cli task update PROJ-123 --append-file - <<'EOF'\n  Deployed in staging.\n  EOF\n  \
        clickup-cli task update PROJ-123 --clear due --add-assignee 123456\n\n\
        --body/--body-file replace the description and print the previous one on stderr.")]
    Update {
        /// Task id, custom id or URL.
        task: String,
        /// New name.
        #[arg(long)]
        name: Option<String>,
        /// Replace the description with this Markdown text.
        #[arg(long, conflicts_with_all = ["body_file", "append", "append_file"])]
        body: Option<String>,
        /// Replace the description with a Markdown file (`-` for stdin).
        #[arg(long, value_name = "FILE", conflicts_with_all = ["append", "append_file"])]
        body_file: Option<PathBuf>,
        /// Append this Markdown text to the description as a dated edit.
        #[arg(long, conflicts_with = "append_file")]
        append: Option<String>,
        /// Append a Markdown file (`-` for stdin) as a dated edit.
        #[arg(long, value_name = "FILE")]
        append_file: Option<PathBuf>,
        #[command(flatten)]
        fields: TaskFields,
        /// Add an assignee (user id, repeatable).
        #[arg(long = "add-assignee", value_name = "USER_ID")]
        add_assignees: Vec<u64>,
        /// Remove an assignee (user id, repeatable).
        #[arg(long = "remove-assignee", value_name = "USER_ID")]
        remove_assignees: Vec<u64>,
        /// Task this one waits on (repeatable; replaces the current ones).
        #[arg(long = "waiting-on", value_name = "TASK")]
        waiting_on: Vec<String>,
        /// Task this one blocks (repeatable; replaces the current ones).
        #[arg(long, value_name = "TASK")]
        blocking: Vec<String>,
        /// Linked task (repeatable; replaces the current ones).
        #[arg(long = "link", value_name = "TASK")]
        links: Vec<String>,
        /// Clear a field: due, start, points or estimate (repeatable).
        #[arg(long, value_name = "FIELD", value_parser = ["due", "start", "points", "estimate"])]
        clear: Vec<String>,
        /// Empty a custom field, by name or id (repeatable).
        #[arg(long = "clear-field", value_name = "NAME")]
        clear_fields: Vec<String>,
    },
    /// Move a task to another list (its home list).
    #[command(
        after_help = "Example:\n  clickup-cli task move PROJ-123 --list \"$(clickup-cli sprint current 90120000020 -o json | jq -r .id)\""
    )]
    Move {
        /// Task id, custom id or URL.
        task: String,
        /// Destination list id or URL.
        #[arg(long)]
        list: String,
    },
    /// Show how long the task stayed in each status (Time in Status ClickApp).
    TimeInStatus {
        /// Task id, custom id or URL.
        task: String,
    },
    /// Add, check, uncheck and remove checklist items.
    #[command(subcommand)]
    Checklist(ChecklistCommand),
    /// Search tasks: API filters, then the terms (any of them) in names, ids and descriptions.
    #[command(after_help = "Examples:\n  clickup-cli task search invoice VAT --list 901200000001\n  \
        clickup-cli task search --mine --todo\n  clickup-cli task search PROJ-123")]
    Search {
        /// Words to look for (case and accents ignored; a task id is fetched directly).
        terms: Vec<String>,
        /// Only this list (id or URL, repeatable).
        #[arg(long = "list", value_name = "LIST")]
        lists: Vec<String>,
        /// Only this space id (repeatable).
        #[arg(long = "space", value_name = "SPACE_ID")]
        spaces: Vec<String>,
        /// Only this status (repeatable).
        #[arg(long = "status")]
        statuses: Vec<String>,
        /// Only tasks assigned to you.
        #[arg(long)]
        mine: bool,
        /// Exclude done and closed tasks.
        #[arg(long)]
        todo: bool,
        /// Include closed tasks.
        #[arg(long)]
        include_closed: bool,
        /// Archived tasks.
        #[arg(long)]
        archived: bool,
        /// Maximum number of tasks.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Debug, Subcommand)]
pub enum CommentCommand {
    /// Add a comment written in Markdown (mentions: [@Name](#user_mention#<user_id>)).
    #[command(after_help = "Example:\n  clickup-cli comment add PROJ-123 --body-file - <<'EOF'\n  \
        Hello [@Jane Roe](#user_mention#123456),\n\n  The fix is deployed.\n  EOF\n\n\
        Images must be attachments of the task: add them with `clickup-cli task attach`, then use their URL.")]
    Add {
        /// Task id, custom id or URL.
        task: String,
        #[command(flatten)]
        body: BodyArgs,
        /// Reply in the thread of this comment id.
        #[arg(long, value_name = "COMMENT_ID")]
        reply_to: Option<String>,
    },
    /// Replace the text of one of your top-level comments (24 h window).
    #[command(after_help = "The new text replaces the old one, which is printed on stderr. Only the images already \
        in the comment can be kept.\nThe window is set by CLICKUP_COMMENT_EDIT_WINDOW_HOURS (default 24, 0 disables).")]
    Edit {
        /// Task id, custom id or URL.
        task: String,
        /// Comment id (from `clickup-cli task view`).
        comment_id: String,
        #[command(flatten)]
        body: BodyArgs,
    },
    /// Delete one of your top-level comments (24 h window); its text is printed.
    Delete {
        /// Task id, custom id or URL.
        task: String,
        /// Comment id (from `clickup-cli task view`).
        comment_id: String,
        /// Do not ask for confirmation (required without a terminal).
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

/// `--append` / `--append-file`, for the commands that add a dated block.
#[derive(Debug, Args, Clone, Default)]
pub struct AppendArgs {
    /// Append this Markdown text as a dated block.
    #[arg(long, conflicts_with = "append_file")]
    pub append: Option<String>,
    /// Append a Markdown file (`-` for stdin) as a dated block.
    #[arg(long, value_name = "FILE")]
    pub append_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Store a personal API token (pk_...) and choose the workspace.
    #[command(after_help = "The token is read from a hidden prompt, or from stdin with --stdin; \
        it is never accepted as an argument.\nExample: clickup-cli auth login --stdin < token.txt")]
    Login {
        /// Read the token from stdin instead of a hidden prompt.
        #[arg(long)]
        stdin: bool,
        /// Workspace (team) id, when the token can access several.
        #[arg(long)]
        team: Option<String>,
    },
    /// Show the logged in user, the workspace and where the token comes from.
    Status,
    /// Print the token, for scripts.
    Token,
}

#[derive(Debug, Args)]
#[command(after_help = "Examples:\n  \
    clickup-cli api user\n  \
    clickup-cli api task/86abc1234 -f include_markdown_description=true\n  \
    clickup-cli api -X PUT task/86abc1234 -F points=3\n  \
    clickup-cli api v3/workspaces/:team/docs\n  \
    clickup-cli api -X POST task/86abc1234/comment --input body.json")]
pub struct ApiCommand {
    /// Path relative to /api/v2 (`task/<id>`), or /api/v3 when it starts with `v3/`; `:team` is the workspace id.
    pub path: String,
    /// HTTP method (GET, POST, PUT, DELETE); GET by default.
    #[arg(short = 'X', long)]
    pub method: Option<String>,
    /// String field key=value: query parameter for GET and DELETE, JSON body field otherwise.
    #[arg(short = 'f', long = "raw-field", value_name = "KEY=VALUE")]
    pub raw_field: Vec<String>,
    /// Typed field key=value: true, false, null and numbers are converted, @file reads a file.
    #[arg(short = 'F', long = "field", value_name = "KEY=VALUE")]
    pub field: Vec<String>,
    /// Raw JSON body from a file, or `-` for stdin.
    #[arg(long, value_name = "FILE")]
    pub input: Option<PathBuf>,
    /// Extra header 'Name: value'.
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub header: Vec<String>,
    /// GET only: follow `page` numbers or `next_cursor` and merge the result arrays.
    #[arg(long)]
    pub paginate: bool,
}

#[derive(Debug, Subcommand)]
pub enum ListCommand {
    /// Show a list: space, folder, statuses in order, space tags and description.
    View {
        /// List id or list URL (.../v/li/<id>).
        list: String,
    },
    /// List the tasks of a list, with their subtasks (one line each).
    #[command(after_help = "Examples:\n  clickup-cli list tasks 901200000001 --mine\n  \
        clickup-cli list tasks 901200000001 --status \"to do\" -o json | jq -r '.[].id'")]
    Tasks {
        /// List id or list URL.
        list: String,
        /// Only this status (repeatable).
        #[arg(long = "status")]
        statuses: Vec<String>,
        /// Only tasks assigned to you.
        #[arg(long)]
        mine: bool,
        /// Include closed tasks.
        #[arg(long)]
        include_closed: bool,
        /// Archived tasks.
        #[arg(long)]
        archived: bool,
        /// Maximum number of tasks; 0 for all (up to 5000, with a warning beyond).
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Replace the description of a list (previous one printed on stderr), or append a dated block.
    Update {
        /// List id or list URL.
        list: String,
        /// Replace the description with this Markdown text.
        #[arg(long, conflicts_with_all = ["body_file", "append", "append_file"])]
        body: Option<String>,
        /// Replace the description with a Markdown file (`-` for stdin).
        #[arg(long, value_name = "FILE", conflicts_with_all = ["append", "append_file"])]
        body_file: Option<PathBuf>,
        #[command(flatten)]
        append: AppendArgs,
    },
}

#[derive(Debug, Subcommand)]
pub enum ChecklistCommand {
    /// Add items to a checklist of the task (created if missing).
    #[command(
        after_help = "Example:\n  clickup-cli task checklist add PROJ-123 --checklist Acceptance --item \"Tests pass\" --item \"Docs\"\n\n\
        Without --checklist, the items go to the task's only checklist, or to a new \"Checklist\"."
    )]
    Add {
        /// Task id, custom id or URL.
        task: String,
        /// Checklist name or id.
        #[arg(long)]
        checklist: Option<String>,
        /// Item to add (repeatable).
        #[arg(long = "item", required = true, value_name = "TEXT")]
        items: Vec<String>,
    },
    /// Check items, by item_id or exact name (see `task view`).
    Check {
        /// Task id, custom id or URL.
        task: String,
        /// Items (item_id or name).
        #[arg(required = true)]
        items: Vec<String>,
    },
    /// Uncheck items, by item_id or exact name.
    Uncheck {
        /// Task id, custom id or URL.
        task: String,
        /// Items (item_id or name).
        #[arg(required = true)]
        items: Vec<String>,
    },
    /// Remove items, with their sub-items.
    Remove {
        /// Task id, custom id or URL.
        task: String,
        /// Items (item_id or name).
        #[arg(required = true)]
        items: Vec<String>,
        /// Do not ask for confirmation (required without a terminal).
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum FieldCommand {
    /// List the custom fields of a list, with their type and options.
    List {
        /// List id or list URL.
        list: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum TagCommand {
    /// List the tags of a space.
    List {
        /// Space id (see `clickup-cli space search` or `list view`).
        space: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum FolderCommand {
    /// Show a folder and its lists, with their dates and task counts.
    View {
        /// Folder id or folder URL (.../v/f/<folder_id>/<space_id>).
        folder: String,
        /// Include archived lists.
        #[arg(long)]
        archived: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum SprintCommand {
    /// Show the list of a sprint folder whose dates include today.
    #[command(
        after_help = "Example:\n  clickup-cli sprint current https://app.clickup.com/9999999/v/f/90120000020/90120000009\n  \
        CLICKUP_SPRINT_FOLDER=90120000020 clickup-cli sprint current -o json | jq -r .id"
    )]
    Current {
        /// Sprint folder id or URL.
        #[arg(env = "CLICKUP_SPRINT_FOLDER", value_name = "FOLDER")]
        folder: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SpaceCommand {
    /// Find spaces by name or id.
    Search {
        /// Part of the name, or the id.
        query: String,
        /// Archived spaces.
        #[arg(long)]
        archived: bool,
    },
    /// Show the folders, lists and docs of a space.
    View {
        /// Space id.
        space_id: String,
        /// Include archived folders and lists.
        #[arg(long)]
        archived: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TimeCommand {
    /// List time entries, grouped by list, task and user (default: your last 30 days).
    #[command(
        after_help = "Examples:\n  clickup-cli time list --start 2026-12-01 --end 2026-12-18\n  clickup-cli time list --task PROJ-123 --all-users"
    )]
    List {
        /// Only this task (id, custom id or URL); without --start, all its entries.
        #[arg(long)]
        task: Option<String>,
        /// From this date: YYYY-MM-DD or "YYYY-MM-DD HH:MM" (local time).
        #[arg(long, value_name = "DATE")]
        start: Option<String>,
        /// Until this date, included (a date alone covers the whole day).
        #[arg(long, value_name = "DATE")]
        end: Option<String>,
        /// Only this list (id or URL).
        #[arg(long)]
        list: Option<String>,
        /// Only this space id.
        #[arg(long, value_name = "SPACE_ID")]
        space: Option<String>,
        /// Entries of every workspace member, not only yours.
        #[arg(long)]
        all_users: bool,
    },
    /// Book time on a task.
    #[command(
        after_help = "Example:\n  clickup-cli time add PROJ-123 --hours 1.5 --start \"2026-12-18 09:00\" --description \"Code review\""
    )]
    Add {
        /// Task id, custom id or URL.
        task: String,
        /// Duration in decimal hours (0.25 = 15 minutes), at most 24.
        #[arg(long)]
        hours: f64,
        /// Start: YYYY-MM-DD or "YYYY-MM-DD HH:MM" (local time); default: now minus the duration.
        #[arg(long, value_name = "DATE")]
        start: Option<String>,
        /// Description of the entry.
        #[arg(long)]
        description: Option<String>,
    },
    /// Change one of your time entries (see `time list` for the entry_id).
    #[command(
        after_help = "Example:\n  clickup-cli time edit 4500000000001 --hours 0.75 --description \"Code review\""
    )]
    Edit {
        /// Time entry id.
        entry: String,
        /// New duration in decimal hours, at most 24.
        #[arg(long)]
        hours: Option<f64>,
        /// New start: YYYY-MM-DD or "YYYY-MM-DD HH:MM" (local time).
        #[arg(long, value_name = "DATE")]
        start: Option<String>,
        /// New description (empty to clear it).
        #[arg(long)]
        description: Option<String>,
        /// Book the entry on this task instead (id, custom id or URL).
        #[arg(long)]
        task: Option<String>,
    },
    /// Start the ClickUp timer on a task.
    Start {
        /// Task id, custom id or URL.
        task: String,
        /// Description of the entry.
        #[arg(long)]
        description: Option<String>,
    },
    /// Stop the running timer.
    Stop,
    /// Show the running timer, if any.
    Current,
    /// Delete one of your time entries; what was deleted is printed.
    Delete {
        /// Time entry id.
        entry: String,
        /// Do not ask for confirmation (required without a terminal).
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DocCommand {
    /// Show a doc and its page tree, or with --page the Markdown of one page.
    View {
        /// Doc id (from `clickup-cli space view` or a .../v/dc/<doc_id> URL).
        doc: String,
        /// Page id: print its Markdown and its date_updated.
        #[arg(long, value_name = "PAGE_ID")]
        page: Option<String>,
    },
    /// Create a doc with its first page (--space or --list), or a page of a doc (--doc).
    #[command(
        after_help = "Examples:\n  clickup-cli doc create --space 90120000009 --name \"Release notes\" --body-file - <<'EOF'\n  # Release notes\n  EOF\n  \
        clickup-cli doc create --doc 2abc-123 --parent-page 2abc-456 --name \"Details\" --body-file notes.md"
    )]
    Create {
        /// New doc in this space.
        #[arg(long, value_name = "SPACE_ID")]
        space: Option<String>,
        /// New doc in this list (id or URL).
        #[arg(long)]
        list: Option<String>,
        /// New page in this existing doc (id or URL).
        #[arg(long, value_name = "DOC_ID")]
        doc: Option<String>,
        /// With --doc: create a sub-page of this page.
        #[arg(long, value_name = "PAGE_ID")]
        parent_page: Option<String>,
        /// Name of the doc and of its first page, or of the page.
        #[arg(long)]
        name: String,
        #[command(flatten)]
        body: BodyArgs,
    },
    /// Replace text in a page: each old_str must occur exactly once; all or nothing.
    #[command(after_help = "The edits file is a JSON array, applied in order:\n  \
        [{\"old_str\": \"exact text from the page\", \"new_str\": \"replacement\"}]\n\n\
        Example:\n  clickup-cli doc edit 2abc-123 2abc-456 --expected-date-updated 1765000000000 --edits-file - <<'EOF'\n  \
        [{\"old_str\": \"- [ ] Deploy\", \"new_str\": \"- [x] Deploy\"}]\n  EOF\n\n\
        Pages holding raw HTML are refused: ClickUp escapes it again at each write.")]
    Edit {
        /// Doc id or doc URL.
        doc: String,
        /// Page id.
        page: String,
        /// JSON file of edits (`-` for stdin).
        #[arg(long, value_name = "FILE")]
        edits_file: PathBuf,
        /// Refuse the edit if the page's date_updated (from `doc view --page`) changed.
        #[arg(long, value_name = "MS")]
        expected_date_updated: Option<String>,
        /// Only check that every old_str matches once; write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Write a whole page (replace, append or prepend) and/or rename it.
    #[command(after_help = "Replacing prints the previous content on stderr. For a few exact changes, \
        prefer `clickup-cli doc edit`.\n\nExample:\n  clickup-cli doc write 2abc-123 2abc-456 --append --body-file - <<'EOF'\n  \
        ## 2026-12-18\n  Deployed.\n  EOF")]
    Write {
        /// Doc id or doc URL.
        doc: String,
        /// Page id.
        page: String,
        /// New page name.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        body: BodyArgs,
        /// Add the text at the end of the page instead of replacing it.
        #[arg(long, conflicts_with = "prepend")]
        append: bool,
        /// Add the text at the start of the page instead of replacing it.
        #[arg(long)]
        prepend: bool,
    },
    /// Delete a doc you created, with all its pages (it goes to the Trash).
    Delete {
        /// Doc id or doc URL.
        doc: String,
        /// Do not ask for confirmation (required without a terminal).
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum MemberCommand {
    /// Find members by name, username or e-mail (case and accents ignored).
    Search {
        /// Name, part of a name, or e-mail.
        query: String,
    },
}

#[cfg(test)]
mod tests {
    #[test]
    fn completion_script_names_the_binary() {
        use clap::CommandFactory;
        let mut out = Vec::new();
        clap_complete::generate(clap_complete::Shell::Bash, &mut super::Cli::command(), "clickup-cli", &mut out);
        let script = String::from_utf8(out).unwrap();
        assert!(script.contains("clickup-cli") && script.contains("comment"), "{script}");
    }

    #[test]
    fn command_definitions_are_valid() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }
}
