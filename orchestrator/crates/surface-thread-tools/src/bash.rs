//! `bash`: the agent of a chat runs one quick shell command over the chat's files (ADR 0143).
//!
//! A [`ThreadToolProvider`] over any [`CommandRunner`]. The binary adds it only where the configuration names a runner.
//!
//! * **`tools/list`** offers the tool to the thread's main caller, when its live card declares no sandbox: an agent that
//!   has a computer of its own keeps the shell it has. An asked agent and a helper's thread get none.
//! * **`tools/call`** is a step of the thread, written before anything runs. The files of the chat are handed to the
//!   runner, the command runs, and each file that is new or changed becomes a file of the chat.
//! * A command that fails is an answer with its exit code, not an error of the tool: the model reads why and goes on.
//!
//! **The command and its output are a person's words**: they are in the step and in the answer, and in no log line,
//! error or metric here. **What the runner says is untrusted** and is held to the limits of the port by its adapter; the
//! files it hands back pass the same checks as a file an agent sends.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use orch_app::{App, AppError, ChatFile, KeepFileError, NewChatFile};
use orch_cell::Cell;
use orch_commands::{
    CommandRunner, Done, Job, LeftOutWhy, MAX_COMMAND_BYTES, MAX_INPUT_BYTES, MAX_INPUT_FILES,
    RunError, Stopped, WorkFile, is_file_name,
};
use orch_core::{ProjectThreads, StepOutput, StepState, ThreadRecord, UserId, report};
use orch_ports::Ports;
use rmcp::ErrorData;
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, MetaObject, Tool, ToolAnnotations};
use serde_json::{Map, json};
use tokio::time::Instant;

use crate::relay::limits::Limits;
use crate::relay::{CallStep, LOADING_EAGER, META_KEY, TASK_OVER, step_of};
use crate::team::{object, refused};
use crate::{ThreadToolProvider, ToolCtx};

/// The name of the tool.
pub const TOOL_NAME: &str = "bash";

/// What a call may take, for the tool's `timeoutSecs`: the wait for a place, the files, the command and the files it made.
const TIMEOUT_SECS: u64 = 60;
/// The most calls at once, in one process and for one person.
const IN_FLIGHT: usize = 8;
const PER_OWNER: usize = 1;
/// How long a call waits for its place.
const PLACE_WAIT: Duration = Duration::from_secs(15);
/// How much time the commands of one person may run in each [`WINDOW`], in one process. A chat needs seconds of it; what
/// is worth stealing (a miner, a password list) needs days.
const TIME_PER_WINDOW: Duration = Duration::from_secs(300);
const WINDOW: Duration = Duration::from_secs(3600);
/// How many files are read from the stores at once.
const READS_AT_ONCE: usize = 8;
/// The most files of the chat an answer names as not there.
const MAX_NAMED_MISSING: usize = 10;

const LABEL: &str = "Quick command";
const ICON: &str = "execute";

const BUSY: &str = "busy: another command is still running, so this one did not run; try again";
const SPENT: &str = "over_limit: the person's commands have run for as long as they may in an hour, so this one did not run; go on without it";
const UNAVAILABLE: &str = "unavailable: commands cannot be run now; go on without it";
const NOT_SHOWN: &str =
    "the person cannot be shown this command now, so it did not run; go on without it";
const BAD_ARGUMENTS: &str = "invalid: give one argument, command, a text of at most 32 KiB";

/// A model that is not told so writes a link to the file, which leads nowhere.
const HANDED_OVER: &str =
    "[the person has these files now, shown beside your answer: name them, write no link or path] ";

const DESCRIPTION: &str = "Run a quick shell command: ls, cat, grep, sed, awk, sort, jq, tar, zip, unzip, python3 and \
the like. It is much faster and more exact than doing the work in your head: use it to look into a file, count, \
calculate, convert, or make a file. Look at a file with head -5 and wc -l, never cat a \
large one. For a table use python3 with csv, over the whole file, and print exactly what was asked. You know only what a \
command printed.\n\
The files of this conversation are in the working directory, /work: run ls to see their exact names, and quote them. A new or changed file there is \
handed to the person as a file of the conversation, so write only what they should get; put anything else in /tmp. A \
folder is not handed over: zip it.\n\
Every call starts afresh: nothing but the files of the conversation is kept, so do what belongs together in one command. \
python3 has the standard library and no other package. There is no network and nothing can be installed. A command may \
run for 15 seconds, one python3 for 10.";

/// The provider of `bash`.
pub struct BashTools<P: Ports> {
    shared: Arc<Shared<P>>,
}

struct Shared<P: Ports> {
    app: Arc<App<P>>,
    runner: Arc<dyn CommandRunner>,
    places: Limits,
    spent: Spent,
}

impl<P: Ports> fmt::Debug for BashTools<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BashTools").finish_non_exhaustive()
    }
}

impl<P: Ports> BashTools<P> {
    /// The tool over `app`, its commands run by `runner`.
    pub fn new(app: Arc<App<P>>, runner: Arc<dyn CommandRunner>) -> Self {
        BashTools {
            shared: Arc::new(Shared {
                app,
                runner,
                places: Limits::new(IN_FLIGHT, PER_OWNER, PLACE_WAIT),
                spent: Spent::default(),
            }),
        }
    }
}

/// How long each person's commands ran in their current window. In memory and per process: a guard, not a bill.
#[derive(Default)]
struct Spent {
    people: Cell<HashMap<UserId, (Instant, Duration)>>,
}

impl Spent {
    fn is_over(&self, person: &UserId) -> bool {
        self.people.with(|people| {
            people.retain(|_, (began, _)| began.elapsed() < WINDOW);
            people
                .get(person)
                .is_some_and(|(_, spent)| *spent >= TIME_PER_WINDOW)
        })
    }

    fn add(&self, person: &UserId, time: Duration) {
        self.people.with(|people| {
            let entry = people
                .entry(person.clone())
                .or_insert_with(|| (Instant::now(), Duration::ZERO));
            entry.1 += time;
        });
    }
}

fn definition() -> Tool {
    let input = json!({
        "type": "object", "additionalProperties": false, "required": ["command"],
        "properties": {
            "command": {"type": "string", "minLength": 1, "maxLength": MAX_COMMAND_BYTES,
                "description": "What bash runs. It may have several lines."}
        }
    });
    let mut meta = Map::new();
    meta.insert(
        META_KEY.to_owned(),
        json!({"reportsStep": true, "timeoutSecs": TIMEOUT_SECS, "loading": LOADING_EAGER}),
    );
    Tool::new(TOOL_NAME, DESCRIPTION, object(input))
        .with_title("Run a quick command")
        .with_annotations(
            ToolAnnotations::default()
                .read_only(false)
                .destructive(false)
                .idempotent(false)
                .open_world(false),
        )
        .with_meta(MetaObject(meta))
}

/// The command of the arguments, when they are what the tool takes.
fn command_of(args: &JsonObject) -> Option<String> {
    let command = args.get("command")?.as_str()?;
    (args.len() == 1 && !command.trim().is_empty() && command.len() <= MAX_COMMAND_BYTES)
        .then(|| command.to_owned())
}

/// What a file of the chat is called in the working directory: its name, or one made from its content.
fn name_of(file: &ChatFile) -> String {
    match &file.filename {
        Some(name) if is_file_name(name) => name.clone(),
        _ => {
            let extension = match file.media_type.as_str() {
                "application/json" => "json",
                "application/pdf" => "pdf",
                "image/gif" => "gif",
                "image/jpeg" => "jpg",
                "image/png" => "png",
                "image/webp" => "webp",
                "audio/ogg" => "ogg",
                "text/csv" => "csv",
                "text/markdown" => "md",
                t if t.starts_with("text/") => "txt",
                _ => "bin",
            };
            format!("file-{}.{extension}", file.sha256.get(..8).unwrap_or("0"))
        }
    }
}

/// The files of the chat a command gets, and the names of those it does not.
struct Inputs {
    files: Vec<WorkFile>,
    missing: Vec<String>,
}

/// Which of `files` (the newest first) go in: the newest of each name, as many as there is room for.
fn chosen(files: Vec<ChatFile>) -> (Vec<(String, ChatFile)>, Vec<String>) {
    let mut names = BTreeSet::new();
    let (mut taken, mut missing) = (Vec::new(), Vec::new());
    let mut room = MAX_INPUT_BYTES as u64;
    for file in files {
        let name = name_of(&file);
        if !names.insert(name.clone()) {
            continue;
        }
        if taken.len() < MAX_INPUT_FILES && file.size <= room {
            room -= file.size;
            taken.push((name, file));
        } else {
            missing.push(name);
        }
    }
    (taken, missing)
}

/// What the model reads.
fn text_of(
    done: &Done,
    missing: &[String],
    kept: &[String],
    not_kept: &[(String, String)],
) -> String {
    let mut text = String::new();
    let mut section = |title: &str, body: &str| {
        if !body.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(title);
            text.push_str(body);
        }
    };
    section("", &done.stdout);
    section("[errors]\n", &done.stderr);
    match done.stopped {
        Some(Stopped::Time) => section(
            "[stopped]\n",
            "it took too long: a command may run for 15 seconds, one python3 for 10",
        ),
        Some(Stopped::Limit) => section(
            "[stopped]\n",
            "it wanted more memory, room or work than a quick command may have",
        ),
        None if done.exit_code != 0 => section("[exit code] ", &done.exit_code.to_string()),
        None => {}
    }
    section(HANDED_OVER, &kept.join(", "));
    for (name, why) in not_kept {
        section("[not handed to the person] ", &format!("{name}: {why}"));
    }
    if !missing.is_empty() {
        let named = &missing[..missing.len().min(MAX_NAMED_MISSING)];
        let mut list = named.join(", ");
        if missing.len() > named.len() {
            list.push_str(&format!(" and {} more", missing.len() - named.len()));
        }
        section(
            "[files of the conversation that are not in /work, too large, too many or gone] ",
            &list,
        );
    }
    if text.is_empty() {
        text.push_str("[no output]");
    }
    text
}

impl<P: Ports> Shared<P> {
    /// The thread of the call, when the task of its token still runs on it.
    async fn live(&self, ctx: &ToolCtx) -> Result<Option<ThreadRecord>, AppError> {
        Ok(self
            .app
            .thread_for_tools(ctx.claims.thread)
            .await?
            .filter(|thread| !thread.state.is_terminal() && thread.job.number == ctx.claims.job))
    }

    async fn inputs(&self, thread: &ThreadRecord) -> Result<Inputs, AppError> {
        let (taken, mut missing) = chosen(self.app.chat_files(thread).await?.files);
        let mut reads = futures::stream::iter(taken)
            .map(|(name, file)| async move {
                let bytes = self
                    .app
                    .read_chat_file(thread, &file, MAX_INPUT_BYTES as u64)
                    .await?;
                Ok::<_, AppError>((name, bytes))
            })
            .buffered(READS_AT_ONCE);
        let mut files = Vec::new();
        while let Some(read) = reads.next().await {
            match read? {
                (name, Some(bytes)) => files.push(WorkFile {
                    name,
                    data: bytes.into(),
                }),
                (name, None) => missing.push(name),
            }
        }
        Ok(Inputs { files, missing })
    }

    /// Makes the files of `done` files of the chat: the names of those that are, and why the others are not.
    async fn keep(
        &self,
        ctx: &ToolCtx,
        step: &str,
        files: Vec<WorkFile>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let (mut kept, mut not) = (Vec::new(), Vec::new());
        for (n, file) in files.into_iter().enumerate() {
            let claims = &ctx.claims;
            let key = format!("bash:{}:{step}:{n}:{}", claims.job, file.data.len());
            let new = NewChatFile {
                name: file.name.clone(),
                bytes: file.data.into(),
            };
            match self
                .app
                .keep_chat_file(claims.thread, &claims.agent, claims.job, new, key)
                .await
            {
                Ok(()) => kept.push(file.name),
                Err(KeepFileError::Failed(error)) => {
                    tracing::warn!(thread = %claims.thread, error = %report(&error), "a file of a quick command could not be kept");
                    not.push((file.name, "it could not be kept now".to_owned()));
                }
                Err(why) => not.push((file.name, why.to_string())),
            }
        }
        (kept, not)
    }

    /// Runs `command`: the text for the model, and whether it ended as it should.
    async fn run(
        &self,
        ctx: &ToolCtx,
        thread: &ThreadRecord,
        step: &str,
        command: String,
    ) -> Result<(String, bool), &'static str> {
        let person = &thread.owner;
        let Ok(_places) = self.places.acquire(person).await else {
            return Err(BUSY);
        };
        if self.spent.is_over(person) {
            return Err(SPENT);
        }
        let inputs = self.inputs(thread).await.map_err(|error| {
            tracing::warn!(thread = %thread.id, error = %report(&error), "the files of a chat could not be read for a quick command");
            UNAVAILABLE
        })?;
        let job = Job {
            command,
            files: inputs.files,
        };
        let began = Instant::now();
        let ran = self.runner.run(job).await;
        self.spent.add(person, began.elapsed());
        let mut done = ran.map_err(|error| {
            tracing::warn!(thread = %thread.id, %error, "a quick command did not run");
            match error {
                RunError::Busy => BUSY,
                _ => UNAVAILABLE,
            }
        })?;
        let files = std::mem::take(&mut done.files);
        let (kept, mut not_kept) = self.keep(ctx, step, files).await;
        for left in &done.left_out {
            let why = match left.why {
                LeftOutWhy::Folder => "it is a folder; zip it, or put it in /tmp",
                LeftOutWhy::TooLarge => "it is too large",
                LeftOutWhy::TooMany => "there are too many files; zip them",
            };
            not_kept.push((left.name.clone(), why.to_owned()));
        }
        let good = done.exit_code == 0 && done.stopped.is_none();
        Ok((text_of(&done, &inputs.missing, &kept, &not_kept), good))
    }

    async fn call(
        self: Arc<Self>,
        ctx: ToolCtx,
        thread: ThreadRecord,
        args: JsonObject,
    ) -> CallToolResult {
        let Some(command) = command_of(&args) else {
            return refused(BAD_ARGUMENTS);
        };
        let (actor, template) = step_of(&self.app, &ctx, LABEL.to_owned(), ICON.to_owned()).await;
        let id = template.id.clone();
        let Some(step) = CallStep::start_seen(
            Arc::clone(&self.app),
            ctx.claims.thread,
            actor,
            template,
            args,
        )
        .await
        else {
            return refused(NOT_SHOWN);
        };
        let ran = self.run(&ctx, &thread, &id, command).await;
        let (text, good) = match &ran {
            Ok((text, good)) => (text.clone(), *good),
            Err(why) => ((*why).to_owned(), false),
        };
        let output = StepOutput {
            // the person needs no word on how to write an answer
            text: text.replace(HANDED_OVER, "[new files] "),
            error: !good,
            ..StepOutput::default()
        };
        let state = if good {
            StepState::Completed
        } else {
            StepState::Failed
        };
        step.end(state, None, Some(output)).await;
        match ran {
            // a command that failed ran: the model reads its exit code
            Ok(_) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(why) => refused(why),
        }
    }
}

/// Whether the thread is a person's line in a shared project. Its agent finds the chat that has the files, so it gets no shell: a
/// small model that had one looked for the project's chats with `ls`.
pub(crate) fn is_line(ctx: &ToolCtx) -> bool {
    matches!(
        ProjectThreads::parse(&ctx.owner),
        Some(ProjectThreads::Line(..))
    )
}

impl<P: Ports> ThreadToolProvider for BashTools<P> {
    async fn list(&self, ctx: &ToolCtx) -> Vec<Tool> {
        if is_line(ctx) || !ctx.claims.caller.is_main() || ctx.team_member_only {
            return Vec::new();
        }
        match self.shared.live(ctx).await {
            Ok(Some(thread)) if self.shared.app.agent_has_no_sandbox(&thread).await => {
                vec![definition()]
            }
            Ok(_) => Vec::new(),
            Err(error) => {
                tracing::warn!(thread = %ctx.claims.thread, error = %report(&error), "a thread could not be read; bash is left out");
                Vec::new()
            }
        }
    }

    async fn call(
        &self,
        ctx: &ToolCtx,
        name: &str,
        args: JsonObject,
    ) -> Option<Result<CallToolResult, ErrorData>> {
        if name != TOOL_NAME || is_line(ctx) {
            return None;
        }
        if !ctx.claims.caller.is_main() || ctx.team_member_only {
            return Some(Ok(refused(
                "not_main_caller: only the agent the conversation is addressed to runs commands",
            )));
        }
        let thread = match self.shared.live(ctx).await {
            Ok(Some(thread)) => thread,
            Ok(None) => return Some(Ok(refused(TASK_OVER))),
            Err(error) => {
                tracing::warn!(thread = %ctx.claims.thread, error = %report(&error), "a thread could not be read for a quick command");
                return Some(Ok(refused(UNAVAILABLE)));
            }
        };
        // In a task of its own: a client that goes away in the middle leaves no file without the end of its step.
        let run = Arc::clone(&self.shared).call(ctx.clone(), thread, args);
        Some(match tokio::spawn(run).await {
            Ok(result) => Ok(result),
            Err(error) => {
                tracing::error!(thread = %ctx.claims.thread, %error, "a quick command did not end");
                Err(ErrorData::internal_error("internal error", None))
            }
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::collections::BTreeMap;

    use orch_app::ChatFileBy;
    use serde_json::Value;

    use super::*;

    fn file(name: Option<&str>, size: u64, seq: i64) -> ChatFile {
        ChatFile {
            sha256: format!("{seq:08x}{:056x}", 0),
            size,
            media_type: "text/csv".into(),
            filename: name.map(str::to_owned),
            seq,
            by: ChatFileBy::Person,
        }
    }

    #[test]
    fn the_newest_of_a_name_goes_in_and_what_has_no_room_is_named() {
        let (taken, missing) = chosen(vec![
            file(Some("a.csv"), 1, 9),
            file(Some("big"), MAX_INPUT_BYTES as u64, 8),
            file(Some("a.csv"), 2, 7),
            file(None, 3, 6),
            file(Some("../x"), 3, 5),
        ]);
        let names: BTreeMap<_, _> = taken.iter().map(|(n, f)| (n.as_str(), f.seq)).collect();
        assert_eq!(names["a.csv"], 9);
        assert_eq!(names.len(), 3);
        assert!(names.keys().all(|name| is_file_name(name)));
        assert!(names.contains_key("file-00000006.csv"));
        assert_eq!(missing, ["big"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_person_who_used_their_time_waits_for_the_next_window() {
        let spent = Spent::default();
        let (ann, bob) = (UserId::new("ann"), UserId::new("bob"));
        assert!(!spent.is_over(&ann));
        spent.add(&ann, TIME_PER_WINDOW);
        assert!(spent.is_over(&ann));
        assert!(!spent.is_over(&bob));
        tokio::time::advance(WINDOW).await;
        assert!(!spent.is_over(&ann));
    }

    #[test]
    fn a_text_says_what_happened_and_never_nothing() {
        let done = Done {
            exit_code: 2,
            stdout: "out".into(),
            stderr: "no\n".into(),
            ..Done::default()
        };
        assert_eq!(
            text_of(&done, &[], &["a.zip".into()], &[]),
            format!("out\n[errors]\nno\n[exit code] 2\n{HANDED_OVER}a.zip")
        );
        assert_eq!(text_of(&Done::default(), &[], &[], &[]), "[no output]");
    }

    #[test]
    fn the_definition_says_it_reports_its_step_and_takes_a_command_alone() {
        let shown = serde_json::to_value(definition()).unwrap();
        assert_eq!(shown["inputSchema"]["additionalProperties"], json!(false));
        assert_eq!(shown["_meta"][META_KEY]["reportsStep"], json!(true));
        let args = |value: Value| value.as_object().unwrap().clone();
        assert_eq!(command_of(&args(json!({"command": "ls"}))).unwrap(), "ls");
        for bad in [
            json!({}),
            json!({"command": " "}),
            json!({"command": 1}),
            json!({"command": "ls", "x": 1}),
        ] {
            assert_eq!(command_of(&args(bad)), None);
        }
    }
}
