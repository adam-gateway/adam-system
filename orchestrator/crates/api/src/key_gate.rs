//! Which procedures an API key may call (ADR 0141). The list is closed: a procedure that is not in it answers a key 403
//! `key_forbidden`, so a new one is never open to keys by accident. The scopes are the edge's to stamp
//! ([`EdgeKey`]); the permissions the policy checks behind this are a second fence, not the first.

use orch_core::{EdgeKey, EdgeKeyScope, KeyPledgeRefusal};

use crate::problem::Problem;

/// What `chats:read` opens.
const READ: [&str; 12] = [
    "listThreads",
    "searchThreads",
    "getThread",
    "getThreadHistory",
    "connectThread",
    "listThreadArtifacts",
    "readArtifact",
    "readFile",
    "listAgents",
    "getAgentCapabilities",
    "listMyCloudAgents",
    "listSharedCloudAgents",
];
/// What `chats:write` opens. The answer to a message streams back on the call itself.
const WRITE: [&str; 3] = ["runAgent", "cancelThread", "uploadFile"];
/// What `chats:delete` opens.
const DELETE: [&str; 1] = ["deleteThread"];

const fn opened_by(scope: EdgeKeyScope) -> &'static [&'static str] {
    match scope {
        EdgeKeyScope::Read => &READ,
        EdgeKeyScope::Write => &WRITE,
        EdgeKeyScope::Delete => &DELETE,
    }
}

/// The procedure a path calls: `/rpc/procedure.{name}` or `/rpc/subscribe/procedure.{name}`, under the server's base path
/// or none. A batch names its procedures in its body, so it is none.
fn procedure_of(path: &str) -> Option<&str> {
    let (before, last) = path.rsplit_once('/')?;
    let before = before.strip_suffix("/subscribe").unwrap_or(before);
    before.ends_with("/rpc").then_some(())?;
    last.strip_prefix("procedure.")
}

/// Refuses what `key` may not call. `path` is the request's own, as it arrived.
pub(crate) fn check(key: &EdgeKey, path: &str) -> Result<(), Problem> {
    let allowed = procedure_of(path).is_some_and(|name| {
        key.scopes
            .iter()
            .any(|scope| opened_by(*scope).contains(&name))
    });
    if allowed {
        return Ok(());
    }
    let refusal = KeyPledgeRefusal::Forbidden;
    Err(Problem::forbidden(refusal.to_string()).with_code(refusal.code()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use orch_core::EdgeKeyId;
    use orch_rpc::registry::Module;

    use super::*;

    fn key(scopes: &[EdgeKeyScope]) -> EdgeKey {
        EdgeKey {
            id: EdgeKeyId::parse("key_a1").unwrap(),
            scopes: scopes.iter().copied().collect(),
        }
    }

    #[test]
    fn a_scope_opens_its_own_procedures_and_no_other() {
        let all: BTreeSet<&str> = Module::ALL
            .into_iter()
            .flat_map(|module| module.routes().iter().map(|route| route.name))
            .collect();
        for scope in EdgeKeyScope::ALL {
            let key = key(&[scope]);
            for name in opened_by(scope) {
                assert!(all.contains(name), "{name} is no procedure");
            }
            for name in &all {
                let open = check(&key, &format!("/rpc/procedure.{name}")).is_ok();
                assert_eq!(open, opened_by(scope).contains(name), "{scope:?} {name}");
            }
        }
    }

    #[test]
    fn a_path_that_names_no_procedure_is_closed() {
        let all = key(&EdgeKeyScope::ALL);
        for open in [
            "/rpc/procedure.getThread",
            "/rpc/subscribe/procedure.connectThread",
            "/base/rpc/procedure.getThread",
        ] {
            assert!(check(&all, open).is_ok(), "{open}");
        }
        for closed in [
            "/rpc/batch",
            "/rpc/getThread",
            "/rpc/procedure.getThread/",
            "/rpc/procedure.getthread",
            "/rpc/procedure%2EgetThread",
            "/api/threads",
            "/procedure.getThread",
            "/other/procedure.getThread",
            "",
        ] {
            assert!(check(&all, closed).is_err(), "{closed}");
        }
        assert!(check(&key(&[]), "/rpc/procedure.getThread").is_err());
    }
}
