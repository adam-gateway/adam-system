//! Whether an App delivery may start a person's task (ADR 0151), and which delivery it is. Pure, as
//! [`classify`](super::classify) is.
//!
//! Who may start a run is the rule of ADR 0136: whoever has one of the trusted associations, or did what only somebody with
//! rights on the repository can (a label, a push). A bot never does, so two Apps cannot keep each other busy.

use orch_core::GithubHappening;
use orch_ports::Happened;
use serde_json::Value;

use super::classify::{Ctx, is_own};

/// What `v` starts tasks by; `None` for a delivery that starts none.
pub(crate) fn happened(event: &str, v: &Value, ctx: &Ctx<'_>) -> Option<Happened> {
    let text = |at: &str| v.pointer(at).and_then(Value::as_str);
    let number = |at: &str| v.pointer(at).and_then(Value::as_u64);
    if text("/sender/type") != Some("User") || is_own(text("/sender/login"), ctx.bot_login) {
        return None;
    }
    let trusted = |at: &str| {
        let association = text(at)?;
        let mut trusted = ctx.cfg.triggers.iter();
        trusted
            .any(|t| t.eq_ignore_ascii_case(association))
            .then_some(())
    };
    let repository = number("/repository/id")?;
    let (happening, which) = match (event, text("/action")) {
        ("issues", Some("opened")) => {
            trusted("/issue/author_association")?;
            (
                GithubHappening::IssueOpened,
                number("/issue/number")?.to_string(),
            )
        }
        ("pull_request", Some("opened")) => {
            trusted("/pull_request/author_association")?;
            let number = number("/pull_request/number")?;
            (GithubHappening::PullRequestOpened, number.to_string())
        }
        ("issue_comment", Some("created")) => {
            trusted("/comment/author_association")?;
            (GithubHappening::Comment, number("/comment/id")?.to_string())
        }
        ("pull_request_review", Some("submitted")) => {
            trusted("/review/author_association")?;
            (GithubHappening::Review, number("/review/id")?.to_string())
        }
        ("issues" | "pull_request", Some("labeled")) => {
            let node = if event == "issues" {
                "issue"
            } else {
                "pull_request"
            };
            let happening = GithubHappening::parse("label", Some(text("/label/name")?))?;
            // the same label may be put on again later: that is another time
            let which = format!(
                "{node}:{}:{}",
                number(&format!("/{node}/number"))?,
                text(&format!("/{node}/updated_at"))?
            );
            (happening, which)
        }
        ("push", _) => {
            let branch = text("/ref")?.strip_prefix("refs/heads/")?;
            let deleted = v.get("deleted").and_then(Value::as_bool) == Some(true);
            if deleted || text("/repository/default_branch") != Some(branch) {
                return None;
            }
            (GithubHappening::Push, text("/after")?.to_owned())
        }
        _ => return None,
    };
    Some(Happened {
        identity: format!("{}:{repository}:{which}", happening.as_str()),
        happening,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::super::GithubAppsConfig;
    use super::*;

    fn read(event: &str, v: &Value) -> Option<Happened> {
        let cfg = GithubAppsConfig::default();
        let ctx = Ctx {
            hook: "hk_1",
            bot_login: "another-alice[bot]",
            cfg: &cfg,
        };
        happened(event, v, &ctx)
    }

    /// An event of `node`, by a person with `association`.
    fn by(action: &str, node: &str, association: &str) -> Value {
        json!({
            "action": action,
            "repository": {"id": 7, "default_branch": "main"},
            "sender": {"login": "bob", "type": "User"},
            "label": {"name": "Needs docs"},
            node: {"number": 9, "id": 90, "author_association": association, "updated_at": "2026-10-01T00:00:00Z"},
        })
    }

    #[test]
    fn a_trusted_person_starts_each_and_a_stranger_none() {
        for (event, action, node, want, identity) in [
            (
                "issues",
                "opened",
                "issue",
                "issue_opened",
                "issue_opened:7:9",
            ),
            (
                "pull_request",
                "opened",
                "pull_request",
                "pull_request_opened",
                "pull_request_opened:7:9",
            ),
            (
                "issue_comment",
                "created",
                "comment",
                "comment",
                "comment:7:90",
            ),
            (
                "pull_request_review",
                "submitted",
                "review",
                "review",
                "review:7:90",
            ),
        ] {
            let got = read(event, &by(action, node, "MEMBER")).unwrap();
            assert_eq!(
                (got.happening.as_str(), got.identity.as_str()),
                (want, identity)
            );
            assert_eq!(
                read(event, &by(action, node, "CONTRIBUTOR")),
                None,
                "{event}"
            );
            assert_eq!(read(event, &by("edited", node, "MEMBER")), None, "{event}");
        }
    }

    #[test]
    fn a_label_is_its_own_name_on_an_issue_and_on_a_pull_request() {
        for (event, node) in [("issues", "issue"), ("pull_request", "pull_request")] {
            // whoever may label has rights on the repository, whoever opened it
            let got = read(event, &by("labeled", node, "NONE")).unwrap();
            assert_eq!(got.happening.label(), Some("Needs docs"));
            assert_eq!(
                got.identity,
                format!("label:7:{node}:9:2026-10-01T00:00:00Z")
            );
        }
    }

    #[test]
    fn a_push_counts_on_the_default_branch_alone() {
        let push = |branch: &str, deleted: bool| {
            json!({
                "ref": format!("refs/heads/{branch}"), "after": "abc", "deleted": deleted,
                "repository": {"id": 7, "default_branch": "main"},
                "sender": {"login": "bob", "type": "User"},
            })
        };
        assert_eq!(
            read("push", &push("main", false)).unwrap().identity,
            "push:7:abc"
        );
        assert_eq!(read("push", &push("fix", false)), None);
        assert_eq!(read("push", &push("main", true)), None);
    }

    #[test]
    fn no_bot_starts_a_task() {
        for sender in [
            json!({"login": "another-alice[bot]", "type": "Bot"}),
            json!({"login": "another-alice[bot]", "type": "User"}),
            json!({"login": "other[bot]", "type": "Bot"}),
            json!({}),
        ] {
            let mut v = by("opened", "issue", "OWNER");
            v["sender"] = sender;
            assert_eq!(read("issues", &v), None);
        }
    }
}
