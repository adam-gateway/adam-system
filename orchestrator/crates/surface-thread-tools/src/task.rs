//! `propose_task`: the agent of a chat suggests a task to its person (ADR 0151, `docs/api/tasks-v1/proposal.md`).
//!
//! A [`ThreadToolProvider`] like the tools of a project line. The rules are the application's ([`App::propose_task`]); this is
//! the tool's face.
//!
//! * **It makes no task.** The person sees a card that opens their form, filled in. They pick the Kombi, the tools and the
//!   monthly limit, and their device signs.
//! * **`tools/list`** offers it to the agent the thread is addressed to, in a chat of one person.
//!
//! No name and no prompt appears in a log line here.

use std::fmt;
use std::sync::Arc;

use orch_app::{App, AppError};
use orch_core::{Classify, ErrorClass, MAX_TASK_NAME_CHARS, MAX_TRIGGERS, TaskDraft, report};
use orch_ports::Ports;
use rmcp::ErrorData;
use rmcp::model::{CallToolResult, JsonObject, Tool, ToolAnnotations};
use serde_json::{Value, json};

use crate::line::always_there;
use crate::team::{invalid, object, refused};
use crate::{ThreadToolProvider, ToolCtx};

/// The name of the tool.
pub const PROPOSE_TASK_TOOL: &str = "propose_task";

const NEXT: &str = "The person sees a card that opens the task's form, filled in. No task exists until they save and sign it. End with one \
     short sentence, and do not say that the task is set up.";

const UNAVAILABLE: &str = "temporarily unavailable; try again";

/// The provider of the tool. Asked for each request; it keeps nothing between calls.
pub struct TaskTools<P: Ports> {
    app: Arc<App<P>>,
}

impl<P: Ports> fmt::Debug for TaskTools<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskTools").finish_non_exhaustive()
    }
}

impl<P: Ports> TaskTools<P> {
    /// The tool over `app`.
    pub fn new(app: Arc<App<P>>) -> Self {
        TaskTools { app }
    }

    /// Whether this call is the thread's own agent, in a chat where a task can be suggested.
    fn offered(&self, ctx: &ToolCtx) -> bool {
        ctx.claims.caller.is_main()
            && !ctx.team_member_only
            && self.app.may_propose_tasks(&ctx.owner)
    }
}

fn definition() -> Tool {
    let input = object(json!({
        "type": "object", "additionalProperties": false, "required": ["prompt", "triggers"],
        "properties": {
            "name": {"type": "string", "maxLength": MAX_TASK_NAME_CHARS, "description": "A short name for the task."},
            "prompt": {"type": "string", "minLength": 1,
                "description": "What to do each time, in the person's language. Whoever does it has not read this \
                    conversation, so it must make sense alone. Leave out when it runs."},
            "newChat": {"type": "boolean",
                "description": "true (the default): each run is a chat of its own. false: all runs go on in one chat."},
            "triggers": {"type": "array", "minItems": 1, "maxItems": MAX_TRIGGERS,
                "description": "What starts a run. Any one of them does.",
                "items": {"type": "object", "additionalProperties": false, "required": ["kind"], "properties": {
                    "kind": {"type": "string", "enum": ["cron", "call", "github"],
                        "description": "cron: at set times. call: when a program of the person's sends a signed request. \
                            github: when something happens in a repository."},
                    "cron": {"type": "string",
                        "description": "For cron: five fields (minute hour day month weekday), such as 0 9 * * 1-5."},
                    "zone": {"type": "string",
                        "description": "For cron: an IANA zone, such as Europe/Berlin, only if the person named one. Left out, it is \
                            the zone of their device."},
                    "name": {"type": "string", "description": "For call: what to call the program."},
                    "repository": {"type": "string", "description": "For github: owner/name. Left out, the person picks it."},
                    "event": {"type": "string",
                        "enum": ["issue_opened", "pull_request_opened", "comment", "review", "push", "label"],
                        "description": "For github: what happens."},
                    "label": {"type": "string", "description": "For github with the event label: its name."}
                }}}
        }
    }));
    Tool::new(
        PROPOSE_TASK_TOOL,
        "Show the person a card with a task that runs by itself later: at set times, when a program calls, or when something \
         happens on GitHub. Call it when they ask for work that repeats or that waits for something, such as \"every morning\" \
         or \"whenever an issue is opened\". If you do not know what to do or when, ask first. It makes no task: the person \
         checks it, sets what it may cost, and saves it.",
        input,
    )
    .with_title("Suggest a task")
    .with_annotations(
        ToolAnnotations::default()
            .read_only(false)
            .destructive(false)
            .idempotent(true)
            .open_world(false),
    )
    // in every request of the model: a small one never looks behind a loader, and answers that it cannot do it
    .with_meta(always_there())
}

fn failure(error: &AppError) -> Result<CallToolResult, ErrorData> {
    match error {
        AppError::NotFound => Ok(refused("no task can be suggested in this conversation")),
        AppError::Unprocessable(detail) => Ok(refused(detail.clone())),
        other => match other.class() {
            ErrorClass::Conflict | ErrorClass::Transient | ErrorClass::RateLimited => {
                tracing::warn!(error = %report(other), "a task could not be suggested for now");
                Ok(refused(UNAVAILABLE))
            }
            class => {
                tracing::error!(error = %report(other), ?class, "a task could not be suggested");
                Err(ErrorData::internal_error("internal error", None))
            }
        },
    }
}

impl<P: Ports> ThreadToolProvider for TaskTools<P> {
    async fn list(&self, ctx: &ToolCtx) -> Vec<Tool> {
        if self.offered(ctx) {
            vec![definition()]
        } else {
            Vec::new()
        }
    }

    async fn call(
        &self,
        ctx: &ToolCtx,
        name: &str,
        args: JsonObject,
    ) -> Option<Result<CallToolResult, ErrorData>> {
        if name != PROPOSE_TASK_TOOL || !self.offered(ctx) {
            return None;
        }
        // the reader names the member that is wrong, which is the agent's own
        let draft: TaskDraft = match serde_json::from_value(Value::Object(args)) {
            Ok(draft) => draft,
            Err(error) => return Some(Err(invalid(error.to_string()))),
        };
        let claims = &ctx.claims;
        let proposed = self
            .app
            .propose_task(claims.thread, claims.job, &claims.agent, draft)
            .await;
        Some(match proposed {
            Ok(proposal) => Ok(CallToolResult::structured(
                json!({"proposal": proposal, "next": NEXT}),
            )),
            Err(error) => failure(&error),
        })
    }
}
