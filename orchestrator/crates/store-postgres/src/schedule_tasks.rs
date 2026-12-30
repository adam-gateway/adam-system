//! The two JSON columns of a task (migration `0113`): `triggers` and `settings`. A value that breaks a rule of the core is
//! not read at all, and the caller calls the row corrupt.

use orch_core::{
    CallKey, GithubHappening, ModelId, ModelPick, ReasoningEffort, RunSettings, Trigger, TriggerId,
    TriggerKind, Triggers,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize)]
struct TriggerRow {
    id: String,
    #[serde(flatten)]
    kind: KindRow,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum KindRow {
    Cron {
        expr: String,
        zone: String,
    },
    Call {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        key: String,
    },
    Github {
        repository: String,
        event: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<ModelId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<ReasoningEffort>,
    #[serde(default)]
    tools: Vec<String>,
    new_chat: bool,
}

pub(crate) fn triggers_to_json(triggers: &Triggers) -> Result<Value, serde_json::Error> {
    let rows: Vec<TriggerRow> = triggers
        .as_slice()
        .iter()
        .map(|trigger| TriggerRow {
            id: trigger.id.to_string(),
            kind: match &trigger.kind {
                TriggerKind::Cron { expr, zone, .. } => KindRow::Cron {
                    expr: expr.clone(),
                    zone: zone.clone(),
                },
                TriggerKind::Call { name, key } => KindRow::Call {
                    name: name.clone(),
                    key: key.to_text(),
                },
                TriggerKind::Github {
                    repository,
                    happening,
                } => KindRow::Github {
                    repository: repository.clone(),
                    event: happening.as_str().to_owned(),
                    label: happening.label().map(str::to_owned),
                },
            },
        })
        .collect();
    serde_json::to_value(rows)
}

pub(crate) fn triggers_of_json(value: Value) -> Option<Triggers> {
    let rows: Vec<TriggerRow> = serde_json::from_value(value).ok()?;
    let triggers: Option<Vec<Trigger>> = rows
        .into_iter()
        .map(|row| {
            let kind = match row.kind {
                KindRow::Cron { expr, zone } => TriggerKind::cron(&expr, &zone).ok()?,
                KindRow::Call { name, key } => TriggerKind::Call {
                    name,
                    key: CallKey::parse(&key)?,
                },
                KindRow::Github {
                    repository,
                    event,
                    label,
                } => {
                    let happening = GithubHappening::parse(&event, label.as_deref())?;
                    TriggerKind::github(&repository, happening).ok()?
                }
            };
            Some(Trigger {
                id: TriggerId::parse(&row.id)?,
                kind,
            })
        })
        .collect();
    Triggers::new(triggers?).ok()
}

/// The column; `None` for the settings every schedule had before there were any.
pub(crate) fn settings_to_json(settings: &RunSettings) -> Result<Option<Value>, serde_json::Error> {
    if settings == &RunSettings::default() {
        return Ok(None);
    }
    let row = SettingsRow {
        name: settings.name.clone(),
        model: settings.pick.model.clone(),
        effort: settings.pick.reasoning_effort,
        tools: settings.tools.clone(),
        new_chat: !settings.one_chat,
    };
    serde_json::to_value(row).map(Some)
}

pub(crate) fn settings_of_json(value: Option<Value>) -> Option<RunSettings> {
    let Some(value) = value else {
        return Some(RunSettings::default());
    };
    let row: SettingsRow = serde_json::from_value(value).ok()?;
    Some(RunSettings {
        name: row.name,
        pick: ModelPick {
            model: row.model,
            reasoning_effort: row.effort,
            limit: None,
            confirmed: false,
        },
        tools: row.tools,
        one_chat: !row.new_chat,
    })
}
