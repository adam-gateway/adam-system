//! `/api/tasks`: a person's tasks (ADR 0151, `docs/api/tasks-v1.md`), over [`orch_app::App`]. The procedures are the API;
//! these routes are the implementation they forward to. **404 `tasks_off` unless `keyPledges.tasks` is on.**
//!
//! | Route | Procedure | Success |
//! |---|---|---|
//! | `GET /api/tasks` | `listTasks` | 200 the tasks, and the schedules made before there were tasks |
//! | `POST /api/tasks` | `createTask` | 201 the task |
//! | `GET /api/tasks/{taskId}` | `getTask` | 200 the task and its last runs |
//! | `PUT /api/tasks/{taskId}` | `updateTask` | 200 the task |
//! | `DELETE /api/tasks/{taskId}` | `deleteTask` | 204 |
//! | `POST /api/tasks/{taskId}/run` | `runTask` | 200 the chat |
//!
//! Every answer is `Cache-Control: no-store`, and no word of a task is logged.

use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Extension, Router};
use orch_app::{AppError, NewTask, NewTrigger, RunRefusal};
use orch_core::{
    AgentId, FiringRefusal, GithubHappening, KeyPledgeRefusal, MAX_SCHEDULES, ModelId, ModelPick,
    ReasoningEffort, RunSettings, Schedule, ScheduleRefusal, ScheduleState, TaskRun, Timetable,
    TriggerId, TriggerKind,
};
use orch_ports::{Ports, Principal};
use orch_signed_call::{public_key_pem, read_public_key};
use serde::{Deserialize, Serialize};

use crate::ApiState;
use crate::links::no_store;
use crate::problem::{ApiError, Problem};
use crate::projects::read_up_to;
use crate::schedules::parse_id;

type ApiResult<T> = Result<T, ApiError>;

/// The largest request body: a prompt is at most 100 000 characters.
const MAX_REQUEST_BYTES: usize = 512 * 1024;

/// Where the call of a trigger is sent, on the host that takes webhooks.
pub(crate) fn call_path(task: &str, trigger: &str) -> String {
    format!("/webhooks/tasks/{task}/{trigger}")
}

/// The routes.
pub(crate) fn routes<P: Ports, S: Clone + Send + Sync + 'static>(state: ApiState<P>) -> Router<S> {
    Router::new()
        .route("/api/tasks", get(list::<P>).post(create::<P>))
        .route(
            "/api/tasks/{id}",
            get(read::<P>).put(update::<P>).delete(delete::<P>),
        )
        .route("/api/tasks/{id}/run", post(run::<P>))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

/// Contract `TaskTrigger`, asked for and answered.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct TriggerBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cron: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// Answered alone: a client that sends back what it read is not refused for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

fn bad_request(detail: &str) -> ApiError {
    Problem::bad_request(detail).with_code("bad_request").into()
}

fn refused(refusal: ScheduleRefusal) -> ApiError {
    AppError::from(refusal).into()
}

fn trimmed(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

impl TriggerBody {
    fn input(self) -> ApiResult<NewTrigger> {
        let id = self
            .id
            .map(|id| {
                TriggerId::parse(&id)
                    .ok_or_else(|| bad_request("a trigger's id is 12 lowercase letters or digits"))
            })
            .transpose()?;
        let kind = match (
            self.kind.as_str(),
            self.cron,
            self.public_key,
            self.repository,
        ) {
            ("cron", Some(expr), None, None) => {
                TriggerKind::cron(&expr, self.zone.as_deref().unwrap_or("UTC")).map_err(refused)?
            }
            ("call", None, Some(pem), None) => TriggerKind::Call {
                name: trimmed(self.name),
                key: read_public_key(&pem).map_err(|_| refused(ScheduleRefusal::BadCallKey))?,
            },
            ("github", None, None, Some(repository)) => {
                let event = self.event.as_deref().unwrap_or_default();
                let happening = GithubHappening::parse(event, self.label.as_deref()).ok_or_else(|| {
                    bad_request("`event` is no event a task starts on, or `label` is missing or not its own")
                })?;
                TriggerKind::github(&repository, happening).map_err(refused)?
            }
            _ => {
                return Err(bad_request(
                    "a trigger is `cron` with `cron` and `zone`, `call` with `publicKey`, or `github` with `repository` and `event`",
                ));
            }
        };
        Ok(NewTrigger { id, kind })
    }

    fn cron(id: String, expr: &str, zone: &str) -> Self {
        TriggerBody {
            id: Some(id),
            kind: "cron".to_owned(),
            cron: Some(expr.to_owned()),
            zone: Some(zone.to_owned()),
            ..TriggerBody::default()
        }
    }

    /// The triggers of `s`. A schedule from before has one, with the letters of its own id.
    fn all(s: &Schedule) -> Vec<Self> {
        let own = || s.id.as_str().trim_start_matches("s-").to_owned();
        match &s.spec.timetable {
            Timetable::Cron { expr, zone, .. } => vec![Self::cron(own(), expr, zone)],
            Timetable::At(at) => vec![TriggerBody {
                id: Some(own()),
                kind: "at".to_owned(),
                at: Some(at.to_string()),
                ..TriggerBody::default()
            }],
            Timetable::Triggers(triggers) => triggers
                .as_slice()
                .iter()
                .map(|trigger| match &trigger.kind {
                    TriggerKind::Cron { expr, zone, .. } => {
                        Self::cron(trigger.id.to_string(), expr, zone)
                    }
                    TriggerKind::Call { name, key } => TriggerBody {
                        id: Some(trigger.id.to_string()),
                        kind: "call".to_owned(),
                        name: name.clone(),
                        public_key: Some(public_key_pem(key)),
                        path: Some(call_path(s.id.as_str(), trigger.id.as_str())),
                        ..TriggerBody::default()
                    },
                    TriggerKind::Github {
                        repository,
                        happening,
                    } => TriggerBody {
                        id: Some(trigger.id.to_string()),
                        kind: "github".to_owned(),
                        repository: Some(repository.clone()),
                        event: Some(happening.as_str().to_owned()),
                        label: happening.label().map(str::to_owned),
                        ..TriggerBody::default()
                    },
                })
                .collect(),
        }
    }
}

/// Contract `PutTaskRequest`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBody {
    #[serde(default)]
    name: Option<String>,
    agent: String,
    prompt: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    tools: Vec<String>,
    new_chat: bool,
    triggers: Vec<TriggerBody>,
}

impl PutBody {
    fn input(self) -> ApiResult<NewTask> {
        let model = self
            .model
            .map(|id| ModelId::parse(&id).map_err(|_| bad_request("`model` is not a model's id")))
            .transpose()?;
        let effort = self
            .effort
            .map(|word| {
                ReasoningEffort::parse(&word)
                    .ok_or_else(|| bad_request("`effort` is not a reasoning level"))
            })
            .transpose()?;
        let triggers: ApiResult<Vec<NewTrigger>> =
            self.triggers.into_iter().map(TriggerBody::input).collect();
        Ok(NewTask {
            agent: AgentId::new(self.agent),
            prompt: self.prompt,
            settings: RunSettings {
                name: trimmed(self.name),
                pick: ModelPick {
                    model,
                    reasoning_effort: effort,
                    limit: None,
                    confirmed: false,
                },
                tools: self.tools,
                one_chat: !self.new_chat,
            },
            triggers: triggers?,
        })
    }
}

/// Contract `Task`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskView {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    agent: String,
    prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'static str>,
    tools: Vec<String>,
    new_chat: bool,
    triggers: Vec<TriggerBody>,
    limit_key: String,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_due: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_refusal: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_refusal_at: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    paused_by_block: bool,
}

impl TaskView {
    fn of(s: &Schedule, owner_blocked: bool) -> ApiResult<Self> {
        let settings = &s.spec.settings;
        Ok(TaskView {
            id: s.id.to_string(),
            name: settings.name.clone(),
            agent: s.spec.agent.to_string(),
            prompt: s.spec.prompt.clone(),
            model: settings.pick.model.as_ref().map(ToString::to_string),
            effort: settings.pick.reasoning_effort.map(|e| e.as_str()),
            tools: settings.tools.clone(),
            new_chat: !settings.one_chat,
            triggers: TriggerBody::all(s),
            limit_key: orch_app::limit_key_of(&s.spec)?,
            created_at: s.created_at.to_string(),
            next_due: s.next_due.map(|t| t.to_string()),
            thread_id: s.thread.map(|t| t.to_string()),
            state: s.state.as_str(),
            stopped_reason: match s.state {
                ScheduleState::Stopped { reason, .. } => Some(reason.as_str()),
                ScheduleState::Active => None,
            },
            last_refusal: s.last_refusal.map(|r| r.reason.as_str()),
            last_refusal_at: s.last_refusal.map(|r| r.at.to_string()),
            paused_by_block: owner_blocked && s.state.is_active(),
        })
    }
}

/// Contract `TaskList`.
#[derive(Serialize)]
struct ListView {
    limit: usize,
    items: Vec<TaskView>,
}

/// Contract `TaskRun`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunView {
    at: String,
    cause: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    thread_id: String,
}

impl RunView {
    fn of(run: TaskRun) -> Self {
        RunView {
            at: run.at.to_string(),
            cause: run.cause.as_str(),
            label: run.label,
            thread_id: run.thread.to_string(),
        }
    }
}

/// Contract `TaskWithRuns`.
#[derive(Serialize)]
struct DetailView {
    task: TaskView,
    runs: Vec<RunView>,
}

/// Contract `TaskStarted`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartedView {
    thread_id: String,
}

async fn list<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(who): Extension<Principal>,
) -> ApiResult<Response> {
    let tasks = state.app.list_tasks(&who).await?;
    let blocked = state.app.schedules_paused_by_block(&who).await;
    let items: ApiResult<Vec<TaskView>> = tasks.iter().map(|t| TaskView::of(t, blocked)).collect();
    let view = ListView {
        limit: MAX_SCHEDULES,
        items: items?,
    };
    Ok(no_store(StatusCode::OK, view))
}

async fn create<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(who): Extension<Principal>,
    request: Request,
) -> ApiResult<Response> {
    let body: PutBody = read_up_to(request, MAX_REQUEST_BYTES).await?;
    let made = state.app.put_task(&who, body.input()?, None).await?;
    Ok(no_store(StatusCode::CREATED, TaskView::of(&made, false)?))
}

async fn read<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (task, runs) = state.app.get_task(&who, &parse_id(&id)?).await?;
    let blocked = state.app.schedules_paused_by_block(&who).await;
    let view = DetailView {
        task: TaskView::of(&task, blocked)?,
        runs: runs.into_iter().map(RunView::of).collect(),
    };
    Ok(no_store(StatusCode::OK, view))
}

async fn update<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
    request: Request,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let body: PutBody = read_up_to(request, MAX_REQUEST_BYTES).await?;
    let made = state.app.put_task(&who, body.input()?, Some(&id)).await?;
    let blocked = state.app.schedules_paused_by_block(&who).await;
    Ok(no_store(StatusCode::OK, TaskView::of(&made, blocked)?))
}

async fn delete<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state.app.delete_task(&who, &parse_id(&id)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn run<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let thread = state
        .app
        .run_task(&who, &parse_id(&id)?)
        .await?
        .map_err(run_problem)?;
    let view = StartedView {
        thread_id: thread.to_string(),
    };
    Ok(no_store(StatusCode::OK, view))
}

/// Why a run did not begin: 409 `task_stopped`, 403 `key_pledge_missing`, 409 `task_waits`, 503, or what refused its message.
pub fn run_problem(refusal: RunRefusal) -> ApiError {
    let conflict = |code: &str| {
        Problem::new(StatusCode::CONFLICT, refusal.to_string())
            .with_code(code)
            .into()
    };
    match refusal {
        RunRefusal::Stopped => conflict("task_stopped"),
        RunRefusal::Held(FiringRefusal::Unsigned) => {
            AppError::from(KeyPledgeRefusal::Missing).into()
        }
        RunRefusal::Held(_) => conflict("task_waits"),
        RunRefusal::Unavailable => AppError::from(KeyPledgeRefusal::Unavailable).into(),
        RunRefusal::Refused(error) => (*error).into(),
    }
}
