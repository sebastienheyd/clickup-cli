//! Library side of the `clickup-cli` command line client.

pub mod cache;
pub mod cli;
pub mod client;
pub mod commands;
pub mod config;
pub mod dates;
pub mod error;
pub mod fields;
pub mod ids;
pub mod members;
pub mod output;
pub mod richtext;

use cli::{
    AuthCommand, ChecklistCommand, Cli, Command, CommentCommand, DocCommand, FieldCommand, FolderCommand, ListCommand,
    MemberCommand, SpaceCommand, SprintCommand, TagCommand, TaskCommand, TimeCommand,
};
use commands::Ctx;
use error::{CliError, Result};

/// Runs a parsed command line.
pub fn run(cli: Cli) -> Result<()> {
    let (output, refresh) = (cli.output, cli.refresh);
    let out = match cli.command {
        Command::Auth(cmd) => run_auth(cmd, output, refresh)?,
        Command::Api(a) => {
            let ctx = Ctx::from_env(output, refresh)?;
            let args = commands::api::ApiArgs {
                path: a.path,
                method: a.method,
                raw_fields: a.raw_field,
                fields: a.field,
                input: a.input,
                headers: a.header,
                paginate: a.paginate,
            };
            let outcome = commands::api::run(&ctx.api, &args)?;
            output::print(&outcome.stdout)?;
            return outcome.error.map_or(Ok(()), Err);
        }
        Command::Task(cmd) => run_task(cmd, &Ctx::from_env(output, refresh)?)?,
        Command::Comment(CommentCommand::Add { task, body, reply_to }) => {
            let text = require_body(body)?;
            commands::comment::add(&Ctx::from_env(output, refresh)?, &task, &text, reply_to.as_deref())?
        }
        Command::Comment(CommentCommand::Edit { task, comment_id, body }) => {
            let text = require_body(body)?;
            let ctx = Ctx::from_env(output, refresh)?;
            let (out, err) = commands::comment::edit(&ctx, &task, &comment_id, &text, edit_window()?)?;
            eprint!("{err}");
            out
        }
        Command::Comment(CommentCommand::Delete { task, comment_id, yes }) => {
            commands::comment::delete(&Ctx::from_env(output, refresh)?, &task, &comment_id, edit_window()?, &|what| {
                confirm(what, yes)
            })?
        }
        Command::Folder(FolderCommand::View { folder, archived }) => {
            commands::folder::view(&Ctx::from_env(output, refresh)?, &folder, archived)?
        }
        Command::Sprint(SprintCommand::Current { folder }) => {
            commands::folder::current_sprint(&Ctx::from_env(output, refresh)?, &folder)?
        }
        Command::Member(MemberCommand::Search { query }) => {
            commands::member::search(&Ctx::from_env(output, refresh)?, &query)?
        }
        Command::Time(TimeCommand::List { task, start, end, list, space, all_users }) => {
            let args = commands::time::ListArgs { task, start, end, list, space, all_users };
            commands::time::list(&Ctx::from_env(output, refresh)?, &args)?
        }
        Command::Time(TimeCommand::Edit { entry, hours, start, description, task }) => {
            let args = commands::time::EditArgs { entry, hours, start, description, task };
            commands::time::edit(&Ctx::from_env(output, refresh)?, &args)?
        }
        Command::Time(TimeCommand::Start { task, description }) => {
            commands::time::start(&Ctx::from_env(output, refresh)?, &task, description.as_deref())?
        }
        Command::Time(TimeCommand::Stop) => commands::time::stop(&Ctx::from_env(output, refresh)?)?,
        Command::Time(TimeCommand::Current) => commands::time::current(&Ctx::from_env(output, refresh)?)?,
        Command::Field(FieldCommand::List { list }) => {
            commands::field::list_fields(&Ctx::from_env(output, refresh)?, &list)?
        }
        Command::Tag(TagCommand::List { space }) => {
            commands::field::list_tags(&Ctx::from_env(output, refresh)?, &space)?
        }
        Command::Time(TimeCommand::Delete { entry, yes }) => {
            commands::time::delete(&Ctx::from_env(output, refresh)?, &entry, &|what| confirm(what, yes))?
        }
        Command::Time(TimeCommand::Add { task, hours, start, description }) => commands::time::add(
            &Ctx::from_env(output, refresh)?,
            &task,
            hours,
            start.as_deref(),
            description.as_deref(),
        )?,
        Command::Completion { shell } => {
            use clap::CommandFactory;
            let mut buf = Vec::new();
            clap_complete::generate(shell, &mut cli::Cli::command(), "clickup-cli", &mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        }
        Command::Doc(cmd) => run_doc(cmd, &Ctx::from_env(output, refresh)?)?,
        Command::List(ListCommand::View { list }) => commands::list::view(&Ctx::from_env(output, refresh)?, &list)?,
        Command::List(ListCommand::Tasks { list, statuses, mine, include_closed, archived, limit }) => {
            let args = commands::list::TasksArgs { list, statuses, mine, include_closed, archived, limit };
            let (out, err) = commands::list::tasks(&Ctx::from_env(output, refresh)?, &args)?;
            eprint!("{err}");
            out
        }
        Command::List(ListCommand::Update { list, body, body_file, append }) => {
            let body = output::read_body(body, body_file)?;
            let append = read_append(append.append, append.append_file)?;
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let ctx = Ctx::from_env(output, refresh)?;
            let (out, err) = commands::list::update(&ctx, &list, body.as_deref(), append.as_deref(), &today)?;
            eprint!("{err}");
            out
        }
        Command::Space(SpaceCommand::Search { query, archived }) => {
            commands::space::search(&Ctx::from_env(output, refresh)?, &query, archived)?
        }
        Command::Space(SpaceCommand::View { space_id, archived }) => {
            commands::space::view(&Ctx::from_env(output, refresh)?, &space_id, archived)?
        }
    };
    output::print(&out)
}

fn run_task(cmd: TaskCommand, ctx: &Ctx) -> Result<String> {
    match cmd {
        TaskCommand::View { task, comments, no_comments, replies, history, download_images } => {
            let args = commands::task_view::ViewArgs { task, comments, no_comments, replies, history, download_images };
            commands::task_view::view(ctx, &args)
        }
        TaskCommand::Move { task, list } => commands::task_extra::move_task(ctx, &task, &list),
        TaskCommand::TimeInStatus { task } => commands::task_extra::time_in_status(ctx, &task),
        TaskCommand::Checklist(c) => match c {
            ChecklistCommand::Add { task, checklist, items } => {
                commands::checklist::add(ctx, &task, checklist.as_deref(), &items)
            }
            ChecklistCommand::Check { task, items } => commands::checklist::set_resolved(ctx, &task, &items, true),
            ChecklistCommand::Uncheck { task, items } => commands::checklist::set_resolved(ctx, &task, &items, false),
            ChecklistCommand::Remove { task, items, yes } => {
                commands::checklist::remove(ctx, &task, &items, &|what| confirm(what, yes))
            }
        },
        TaskCommand::Attach { task, files } => commands::task_attach::attach(ctx, &task, &files),
        TaskCommand::Delete { task, yes } => commands::task_delete::delete(ctx, &task, &|what| confirm(what, yes)),
        TaskCommand::Create { list, name, body, fields, assignees } => {
            let args = commands::task_create::CreateArgs {
                list,
                name,
                body: output::read_body(body.body, body.body_file)?,
                status: fields.status,
                priority: fields.priority,
                due: fields.due,
                start: fields.start,
                estimate: fields.estimate,
                points: fields.points,
                tags: fields.tags,
                parent: fields.parent,
                assignees,
                fields: fields.custom_fields,
            };
            commands::task_create::create(ctx, &args)
        }
        TaskCommand::Update {
            task,
            name,
            body,
            body_file,
            append,
            append_file,
            fields,
            add_assignees,
            remove_assignees,
            waiting_on,
            blocking,
            links,
            clear,
            clear_fields,
        } => {
            let append = read_append(append, append_file)?;
            let args = commands::task_update::UpdateArgs {
                task,
                name,
                status: fields.status,
                priority: fields.priority,
                due: fields.due,
                start: fields.start,
                estimate: fields.estimate,
                points: fields.points,
                tags: fields.tags,
                parent: fields.parent,
                body: output::read_body(body, body_file)?,
                append,
                add_assignees,
                remove_assignees,
                waiting_on,
                blocking,
                links,
                clear,
                fields: fields.custom_fields,
                clear_fields,
            };
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let (out, err) = commands::task_update::update(ctx, &args, &today)?;
            eprint!("{err}");
            Ok(out)
        }
        TaskCommand::Search { terms, lists, spaces, statuses, mine, todo, include_closed, archived, limit } => {
            let args = commands::task_search::SearchArgs {
                terms,
                lists,
                spaces,
                statuses,
                mine,
                todo,
                include_closed,
                archived,
                limit,
            };
            commands::task_search::search(ctx, &args)
        }
    }
}

fn require_body(body: cli::BodyArgs) -> Result<String> {
    output::read_body(body.body, body.body_file)?
        .ok_or_else(|| CliError::Usage("a body is required: --body <text> or --body-file <file|->".into()))
}

fn run_auth(cmd: AuthCommand, output: output::OutputFormat, refresh: bool) -> Result<String> {
    let env = config::process_env;
    let path = config::config_path(&env);
    match cmd {
        AuthCommand::Login { stdin, team } => {
            let token = if stdin {
                output::read_file_or_stdin(std::path::Path::new("-"))?
            } else {
                rpassword::prompt_password("Paste your ClickUp personal API token (pk_...): ")
                    .map_err(|e| CliError::Usage(format!("cannot read the token: {e}; use --stdin")))?
            };
            let token = token.trim().to_string();
            if token.is_empty() {
                return Err(CliError::Usage("empty token".into()));
            }
            let auth = config::Auth { token, team_id: String::new(), token_source: config::TokenSource::File };
            let api = client::Api::new(auth);
            let interactive = !stdin && std::io::IsTerminal::is_terminal(&std::io::stdin());
            let chooser = |teams: &[(String, String)]| choose_team(teams);
            let choose: Option<commands::auth::Chooser> = if interactive { Some(&chooser) } else { None };
            commands::auth::login(&api, &path, team.as_deref(), choose)
        }
        AuthCommand::Status => {
            let ctx = Ctx::from_env(output, refresh)?;
            commands::auth::status(&ctx.api, &path, ctx.json())
        }
        AuthCommand::Token => commands::auth::token(&env, &path),
    }
}

/// Asks on stderr which workspace to use.
fn choose_team(teams: &[(String, String)]) -> Result<String> {
    eprintln!("This token can access several workspaces:");
    for (i, (id, name)) in teams.iter().enumerate() {
        eprintln!("  {}. {name} ({id})", i + 1);
    }
    eprint!("Workspace number: ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    line.trim()
        .parse::<usize>()
        .ok()
        .and_then(|n| teams.get(n.wrapping_sub(1)))
        .map(|(id, _)| id.clone())
        .ok_or_else(|| CliError::Usage(format!("invalid choice: {}", line.trim())))
}

fn run_doc(cmd: DocCommand, ctx: &Ctx) -> Result<String> {
    match cmd {
        DocCommand::View { doc, page } => commands::doc::view(ctx, &commands::doc::parse_doc_id(&doc), page.as_deref()),
        DocCommand::Create { space, list, doc, parent_page, name, body } => {
            let args = commands::doc::CreateArgs {
                space,
                list,
                doc: doc.as_deref().map(commands::doc::parse_doc_id),
                parent_page,
                name,
                body: output::read_body(body.body, body.body_file)?,
            };
            commands::doc::create(ctx, &args)
        }
        DocCommand::Write { doc, page, name, body, append, prepend } => {
            let content = output::read_body(body.body, body.body_file)?;
            let mode = match (append, prepend) {
                (true, _) => commands::doc::WriteMode::Append,
                (_, true) => commands::doc::WriteMode::Prepend,
                _ => commands::doc::WriteMode::Replace,
            };
            let doc = commands::doc::parse_doc_id(&doc);
            let (out, err) = commands::doc::write(ctx, &doc, &page, name.as_deref(), content.as_deref(), mode)?;
            eprint!("{err}");
            Ok(out)
        }
        DocCommand::Delete { doc, yes } => {
            commands::doc::delete(ctx, &commands::doc::parse_doc_id(&doc), &|what| confirm(what, yes))
        }
        DocCommand::Edit { doc, page, edits_file, expected_date_updated, dry_run } => {
            let text = output::read_file_or_stdin(&edits_file)?;
            let edits: Vec<commands::doc::DocEdit> = serde_json::from_str(&text).map_err(|e| {
                CliError::Usage(format!(
                    "the edits file must be a JSON array of {{\"old_str\", \"new_str\"}} objects: {e}"
                ))
            })?;
            let (out, err) = commands::doc::edit(
                ctx,
                &commands::doc::parse_doc_id(&doc),
                &page,
                &edits,
                expected_date_updated.as_deref(),
                dry_run,
            )?;
            eprint!("{err}");
            Ok(out)
        }
    }
}

/// `--append` or `--append-file`, line endings normalized.
fn read_append(append: Option<String>, file: Option<std::path::PathBuf>) -> Result<Option<String>> {
    match (append, file) {
        (Some(_), Some(_)) => Err(CliError::Usage("--append and --append-file cannot be used together".into())),
        (Some(a), None) => Ok(Some(output::normalize_newlines(&a))),
        (None, Some(f)) => Ok(Some(output::normalize_newlines(&output::read_file_or_stdin(&f)?))),
        (None, None) => Ok(None),
    }
}

/// Confirms a deletion: `--yes`, or a "y" typed in a terminal. Without a terminal, `--yes` is required.
fn confirm(question: &str, yes: bool) -> Result<()> {
    use std::io::IsTerminal;
    let terminal = std::io::stdin().is_terminal();
    ask_confirmation(question, yes, terminal, &mut std::io::stdin().lock())
}

fn ask_confirmation(question: &str, yes: bool, terminal: bool, input: &mut dyn std::io::BufRead) -> Result<()> {
    use std::io::Write;
    if yes {
        return Ok(());
    }
    if !terminal {
        return Err(CliError::Usage(format!("{question} Pass --yes to confirm without a terminal.")));
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    if matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "o" | "oui") {
        Ok(())
    } else {
        Err(CliError::Usage("cancelled: nothing was deleted".into()))
    }
}

/// CLICKUP_COMMENT_EDIT_WINDOW_HOURS, default 24.
fn edit_window() -> Result<f64> {
    match config::process_env("CLICKUP_COMMENT_EDIT_WINDOW_HOURS") {
        None => Ok(commands::comment::DEFAULT_EDIT_WINDOW_HOURS),
        Some(v) => v
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|h| h.is_finite())
            .ok_or_else(|| CliError::Usage(format!("CLICKUP_COMMENT_EDIT_WINDOW_HOURS is not a number: {v}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_needs_yes_without_a_terminal() {
        let err = ask_confirmation("Delete X?", false, false, &mut "y\n".as_bytes()).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("--yes"), "{err}");
    }

    #[test]
    fn confirm_accepts_yes_and_y() {
        assert!(ask_confirmation("Delete X?", true, false, &mut "".as_bytes()).is_ok());
        assert!(ask_confirmation("Delete X?", false, true, &mut "y\n".as_bytes()).is_ok());
        assert!(ask_confirmation("Delete X?", false, true, &mut "Oui\n".as_bytes()).is_ok());
    }

    #[test]
    fn confirm_refuses_anything_else() {
        for answer in ["n\n", "\n", "", "yes please\n"] {
            let r = ask_confirmation("Delete X?", false, true, &mut answer.as_bytes());
            assert!(matches!(r, Err(CliError::Usage(_))), "{answer:?}");
        }
    }
}
