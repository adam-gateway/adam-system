//! [`Authenticator`] over the identity the edge in front of the orchestrator stamps on a request it
//! verified (ADR 0119): `x-edge-verified: 1`, `x-edge-sub`, `x-account-id`, `x-edge-device` and
//! `x-edge-kind`. `auth.mode: edge`, and `jwt_or_edge` for a deployment whose other callers still
//! send tokens.
//!
//! **A stamp is a header, and anyone who can reach the listener can write one.** This authenticator
//! cannot tell who sent it, and does not try: the network does (ADR 0122). The API listener is
//! reached by the edge's pods alone, which the deployment's network policy enforces, and the agents
//! call their own listener (`server.agentListener`), which never reads a stamp. It fails closed:
//!
//! - no stamp at all: [`AuthError::Invalid`];
//! - `x-edge-verified` other than `1`, a missing, blank or oversized `x-edge-sub`, one with a control
//!   character, an `x-account-id` that is not the same value: [`AuthError::Invalid`].
//!
//! **An account of several members** ([`EdgeAuth::with_accounts`], off by default, ADR 0147). The edge stamps it as
//! `x-account-id` after it checked that the person is a member. `user` is then the key of that member
//! ([`AccountMember::owner`]) and `subject` stays the person's. It holds for a minute, so an open stream ends and the next
//! request is checked again. An API key never acts for an account.
//!
//! **An API key** ([`EdgeAuth::with_keys`], off by default, ADR 0141). The edge stamps `x-edge-kind: key`, the key's id as
//! `x-api-key-id` and its scopes as `x-edge-scope`, and no device. The principal is then the person **cut** to what the
//! key's scopes about chats need, with [`Principal::edge_key`]. A stamp that names a key in part, or a key with no such
//! scope, is refused, and so is every key while they are off: a key is never read as the person.
//!
//! The [`Principal`] is the person at the identity provider: `user` is the subject as
//! [`UserId::new`] reads it (what `auth.jwt.userClaim: sub` makes of the token's), `subject` is the
//! subject as it is, `client_id` is the stamp's kind, `edge_client` is the stamp's kind and device
//! read as [`EdgeClient`] reads them (a kind outside `phone`, `desktop`, `web`, `agent`, or a device
//! of another shape, is absent; this is the only authenticator that sets it), and `roles` are the ones of `x-edge-roles` when
//! the edge stamps it (it does not yet), else empty, so the deployment's `auth.defaultRole` applies. It never runs out; the lifetime of a stream bounds it.

use jiff::{SignedDuration, Timestamp};
use orch_core::{AccountMember, EdgeClient, EdgeKey, EdgeKeyId, EdgeKeyScope, UserId};
use orch_ports::{AuthError, Authenticator, Credentials, EdgeCredentials, Principal, Role};

/// The longest subject taken: the identity provider's `sub` is at most 255 bytes (OIDC Core 2.).
const MAX_SUB_BYTES: usize = 255;
/// The longest client kind taken.
const MAX_KIND_BYTES: usize = 64;

/// The edge-stamp authenticator. It holds nothing: what it trusts is the listener it is mounted on,
/// which only the edge reaches (ADR 0122).
#[derive(Debug, Clone, Copy, Default)]
pub struct EdgeAuth {
    keys: bool,
    accounts: bool,
}

/// How long a request made for an account of several members may stay open. The edge checked the membership when the
/// request came, and nobody checks it while a stream runs: so the stream ends, and the next one is checked again.
const MEMBER_FOR: SignedDuration = SignedDuration::from_secs(60);

/// The kind the edge stamps on a request made with an API key.
const KEY_KIND: &str = "key";

impl EdgeAuth {
    /// The authenticator.
    pub fn new() -> Self {
        EdgeAuth::default()
    }

    /// Whether a request the edge admitted by an API key is let in.
    #[must_use]
    pub fn with_keys(self, keys: bool) -> Self {
        EdgeAuth { keys, ..self }
    }

    /// Whether a person may act for an account of several members (ADR 0147).
    #[must_use]
    pub fn with_accounts(self, accounts: bool) -> Self {
        EdgeAuth { accounts, ..self }
    }
}

/// A value of the stamp that is text of a closed shape: not blank, no control character (Unicode Cc)
/// and at most `max` bytes. The subject is written to logs, headers and rows.
fn clean(value: &str, max: usize) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && value.len() <= max && !value.chars().any(char::is_control))
        .then_some(trimmed)
}

/// The most roles a stamp may name, and the longest name.
const MAX_ROLES: usize = 16;
const MAX_ROLE_BYTES: usize = 64;

/// `x-edge-roles`: names separated by commas, each of letters, digits, `.`, `_`, `:`, `-` and `/`,
/// none empty, at most 16. `None` for a value that is not that, so that it is refused and never
/// read as fewer roles than the edge said.
fn roles(value: &str) -> Option<Vec<Role>> {
    let names: Vec<&str> = value.split(',').map(str::trim).collect();
    let fit = |n: &&str| {
        !n.is_empty()
            && n.len() <= MAX_ROLE_BYTES
            && n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-' | b'/'))
    };
    (names.len() <= MAX_ROLES && names.iter().all(fit))
        .then(|| names.into_iter().map(Role::new).collect())
}

/// The kind of client: letters, digits, `.`, `_` and `-`, so that it is a fit key for
/// `auth.signingClients` and nothing else.
fn kind(value: Option<&str>) -> Option<&str> {
    value.filter(|k| {
        !k.is_empty()
            && k.len() <= MAX_KIND_BYTES
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })
}

/// The API key of the stamp, `None` when it names none.
fn key(stamp: &EdgeCredentials<'_>, accepted: bool) -> Result<Option<EdgeKey>, AuthError> {
    if stamp.kind != Some(KEY_KIND) && stamp.api_key.is_none() {
        return Ok(None);
    }
    if !accepted {
        return Err(AuthError::invalid_edge("API keys are not accepted here"));
    }
    let id = stamp
        .api_key
        .filter(|_| stamp.kind == Some(KEY_KIND))
        .and_then(|id| EdgeKeyId::parse(id).ok())
        .ok_or_else(|| AuthError::invalid_edge("the edge identity names no usable API key"))?;
    let scopes = EdgeKeyScope::of_list(stamp.scope.unwrap_or(""));
    if scopes.is_empty() {
        return Err(AuthError::invalid_edge(
            "the API key has no scope for this service",
        ));
    }
    Ok(Some(EdgeKey { id, scopes }))
}

/// Who the request is for: the person, or the person in the account the edge says they act for.
fn user(stamp: &EdgeCredentials<'_>, sub: &str, accounts: bool) -> Result<UserId, AuthError> {
    let person = UserId::new(sub);
    if AccountMember::is_key(&person) {
        return Err(AuthError::invalid_edge(
            "the edge identity names no usable subject",
        ));
    }
    let Some(account) = stamp.account_id.map(str::trim).filter(|id| *id != sub) else {
        return Ok(person);
    };
    // Own models rely on this too (ADR 0137): the gateway cannot tell an organisation's account from a person's, and a key
    // of a member owns no model key.
    if !accounts || stamp.kind == Some(KEY_KIND) || stamp.api_key.is_some() {
        return Err(AuthError::invalid_edge(
            "the edge identity names two different subjects",
        ));
    }
    AccountMember::new(account, &person)
        .map(|member| member.owner())
        .ok_or_else(|| AuthError::invalid_edge("the edge identity names no usable account"))
}

fn check(stamp: &EdgeCredentials<'_>, keys: bool, accounts: bool) -> Result<Principal, AuthError> {
    if !stamp.is_stamped() {
        return Err(AuthError::invalid_edge(
            "the request carries no edge identity",
        ));
    }
    if stamp.verified != Some("1") {
        return Err(AuthError::invalid_edge(
            "the edge did not verify the request",
        ));
    }
    let sub = stamp
        .sub
        .and_then(|sub| clean(sub, MAX_SUB_BYTES))
        .ok_or_else(|| AuthError::invalid_edge("the edge identity names no usable subject"))?;
    let user = user(stamp, sub, accounts)?;
    let for_an_account = AccountMember::is_key(&user);
    // Roles the edge stamped, when it does; none otherwise, and the deployment's `auth.defaultRole`
    // applies. A stamp is never read as more than it says: a roles header that is malformed is a 401.
    let roles = match stamp.roles {
        None => Vec::new(),
        Some(value) => roles(value).ok_or_else(|| {
            AuthError::invalid_edge("the edge identity names roles that cannot be read")
        })?,
    };
    let edge_key = key(stamp, keys)?;
    // Read closed: a role this service does not know, an unreadable one and none are a plain member's.
    let manages_account = for_an_account && matches!(stamp.account_role, Some("owner" | "admin"));
    Ok(Principal {
        roles: roles.into_iter().collect(),
        subject: Some(sub.to_owned()),
        // A key whose kind the stamp does not say is a signing client's (ADR 0087, decision 1: fail
        // closed, as for a token with no client): `Some("")`, never `None`.
        client_id: Some(kind(stamp.kind).unwrap_or("").to_owned()),
        // The client of the request, for the thread, the job and their usage: a kind outside the
        // closed set, or a device id of another shape, is absent and never the text that came.
        edge_client: Some(EdgeClient::from_stamp(stamp.kind, stamp.device)),
        key_scopes: edge_key.as_ref().map(|key| {
            let names = key.scopes.iter().flat_map(|scope| scope.permissions());
            names.map(|name| (*name).to_owned()).collect()
        }),
        key_id: None,
        edge_key,
        manages_account,
        expires_at: for_an_account
            .then(|| Timestamp::now().saturating_add(MEMBER_FOR).ok())
            .flatten(),
        ..Principal::of(user)
    })
}

impl Authenticator for EdgeAuth {
    async fn authenticate(&self, credentials: &Credentials<'_>) -> Result<Principal, AuthError> {
        check(&credentials.edge, self.keys, self.accounts)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn auth() -> EdgeAuth {
        EdgeAuth::new()
    }

    fn stamp(sub: &str) -> EdgeCredentials<'_> {
        EdgeCredentials {
            verified: Some("1"),
            sub: Some(sub),
            account_id: Some(sub),
            device: Some("dev-1"),
            kind: Some("phone"),
            roles: None,
            ..EdgeCredentials::default()
        }
    }

    async fn run(edge: EdgeCredentials<'_>) -> Result<Principal, AuthError> {
        auth()
            .authenticate(&Credentials {
                edge,
                ..Credentials::default()
            })
            .await
    }

    #[tokio::test]
    async fn a_stamp_from_the_edge_is_the_person() {
        let principal = run(stamp(" 4F2A-Sub ")).await.unwrap();
        assert_eq!(principal.user.as_str(), "4f2a-sub");
        assert_eq!(principal.subject.as_deref(), Some("4F2A-Sub"));
        assert_eq!(principal.client_id.as_deref(), Some("phone"));
        assert!(
            principal.roles.is_empty(),
            "the deployment's default role applies"
        );
        assert!(principal.email.is_none() && principal.expires_at.is_none());
    }

    #[tokio::test]
    async fn nothing_is_let_in_without_a_stamp() {
        let nothing = EdgeCredentials::default();
        assert!(matches!(run(nothing).await, Err(AuthError::Invalid { .. })));
        // a bearer or the proxy's header is not a stamp
        let other = Credentials {
            bearer: Some("a-token"),
            identity_header: Some("alice@example.com"),
            ..Credentials::default()
        };
        assert!(matches!(
            auth().authenticate(&other).await,
            Err(AuthError::Invalid { .. })
        ));
    }

    #[tokio::test]
    async fn a_stamp_that_is_not_whole_is_refused() {
        let bad: Vec<EdgeCredentials<'_>> = vec![
            EdgeCredentials {
                verified: None,
                ..stamp("s")
            },
            EdgeCredentials {
                verified: Some("0"),
                ..stamp("s")
            },
            EdgeCredentials {
                verified: Some("true"),
                ..stamp("s")
            },
            EdgeCredentials {
                verified: Some(""),
                ..stamp("s")
            },
            EdgeCredentials {
                sub: None,
                ..stamp("s")
            },
            EdgeCredentials {
                sub: Some("  "),
                ..stamp("s")
            },
            EdgeCredentials {
                sub: Some(""),
                ..stamp("s")
            },
            EdgeCredentials {
                sub: Some("a\nb"),
                account_id: Some("a\nb"),
                ..stamp("s")
            },
            EdgeCredentials {
                account_id: Some("other"),
                ..stamp("s")
            },
        ];
        for stamp in bad {
            assert!(
                matches!(run(stamp).await, Err(AuthError::Invalid { .. })),
                "{stamp:?}"
            );
        }
        let long = "a".repeat(256);
        let too_long = EdgeCredentials {
            sub: Some(&long),
            account_id: Some(&long),
            ..stamp("s")
        };
        assert!(run(too_long).await.is_err(), "a subject over 255 bytes");
        let ok = "a".repeat(255);
        let longest = EdgeCredentials {
            sub: Some(&ok),
            account_id: Some(&ok),
            ..stamp("s")
        };
        assert!(run(longest).await.is_ok());
    }

    #[tokio::test]
    async fn roles_are_the_ones_the_edge_stamped_and_none_when_it_stamps_none() {
        let with = |roles: Option<&'static str>| EdgeCredentials {
            roles,
            ..stamp("s")
        };
        let names = |p: Principal| {
            p.roles
                .iter()
                .map(|r| r.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        assert!(names(run(with(None)).await.unwrap()).is_empty());
        assert_eq!(
            names(run(with(Some("user, orchestrator"))).await.unwrap()),
            ["orchestrator", "user"]
        );
        // a header that cannot be read in full is refused, never read as fewer roles
        let too_many = (0..17)
            .map(|i| format!("r{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let too_many: &'static str = Box::leak(too_many.into_boxed_str());
        for bad in ["", "a,,b", "a b", "a\nb", ",", "ünï", too_many] {
            assert!(
                matches!(run(with(Some(bad))).await, Err(AuthError::Invalid { .. })),
                "{bad:?}"
            );
        }
    }

    /// The rule own models rely on (ADR 0137): nobody acts for another account, an organisation's included. Letting one in
    /// starts with refusing own picks for it in `resolve_pick`.
    #[tokio::test]
    async fn an_account_other_than_the_persons_is_refused_which_own_models_rely_on() {
        let err = run(EdgeCredentials {
            account_id: Some("an-organisation"),
            ..stamp("s")
        })
        .await
        .unwrap_err();
        assert!(matches!(err, AuthError::Invalid { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn a_member_of_an_account_is_the_person_there_and_only_for_a_minute() {
        let auth = auth().with_accounts(true);
        let run = async |edge: EdgeCredentials<'static>| {
            auth.authenticate(&Credentials {
                edge,
                ..Credentials::default()
            })
            .await
        };
        let member = run(EdgeCredentials {
            account_id: Some("team-1"),
            ..stamp("4F2A-Sub")
        })
        .await
        .unwrap();
        assert_eq!(member.user.as_str(), "account:team-1:4f2a-sub");
        assert_eq!(member.subject.as_deref(), Some("4F2A-Sub"));
        let left = member.expires_at.unwrap().duration_since(Timestamp::now());
        assert!(left > SignedDuration::from_secs(50) && left <= MEMBER_FOR);

        assert!(!member.manages_account, "no role is a plain member's");
        for (role, manages) in [
            ("owner", true),
            ("admin", true),
            ("billing", false),
            ("member", false),
            ("Owner", false),
            ("owner,admin", false),
            ("", false),
        ] {
            let stamped = |account_id| EdgeCredentials {
                account_id,
                account_role: Some(role),
                ..stamp("4f2a")
            };
            let there = run(stamped(Some("team-1"))).await.unwrap();
            assert_eq!(there.manages_account, manages, "{role:?}");
            // a role says nothing of one's own account
            assert!(!run(stamped(None)).await.unwrap().manages_account);
        }

        // one's own account is as it was
        let own = run(stamp("s")).await.unwrap();
        assert_eq!(own.user.as_str(), "s");
        assert!(own.expires_at.is_none());

        for bad in [
            EdgeCredentials {
                account_id: Some(""),
                ..stamp("s")
            },
            EdgeCredentials {
                account_id: Some("Team"),
                ..stamp("s")
            },
            EdgeCredentials {
                account_id: Some("a:b"),
                ..stamp("s")
            },
            // a key never acts for an account
            EdgeCredentials {
                account_id: Some("team-1"),
                ..key_stamp(Some("key_a1"), Some("chats:read"))
            },
            // nobody signs in under the key of a member
            stamp("account:team-1:s"),
        ] {
            assert!(run(bad).await.is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_kind_the_stamp_does_not_say_is_the_no_client_sentinel() {
        for kind in [None, Some(""), Some("a b"), Some("ph\none")] {
            let principal = run(EdgeCredentials { kind, ..stamp("s") }).await.unwrap();
            assert_eq!(principal.client_id.as_deref(), Some(""), "{kind:?}");
        }
        // no account id is not a refusal: the edge stamps it, but the subject is what counts
        let principal = run(EdgeCredentials {
            account_id: None,
            ..stamp("s")
        })
        .await
        .unwrap();
        assert_eq!(principal.user.as_str(), "s");
    }

    #[tokio::test]
    async fn the_client_is_the_stamps_kind_and_device_each_read_on_its_own() {
        let principal = run(stamp("s")).await.unwrap();
        assert_eq!(
            principal.edge_client,
            Some(EdgeClient::from_stamp(Some("phone"), Some("dev-1")))
        );
        // a kind outside the closed set, or a device of another shape, is absent and never the
        // text that came; the principal still says it came through the edge
        for (kind, device) in [
            (Some("tablet"), Some("dev 1")),
            (Some("Phone"), None),
            (None, Some("")),
        ] {
            let principal = run(EdgeCredentials {
                kind,
                device,
                ..stamp("s")
            })
            .await
            .unwrap();
            assert_eq!(
                principal.edge_client,
                Some(EdgeClient::default()),
                "{kind:?} {device:?}"
            );
        }
        let agent = run(EdgeCredentials {
            kind: Some("agent"),
            device: Some("run-0123.a_b"),
            ..stamp("s")
        })
        .await
        .unwrap()
        .edge_client
        .unwrap();
        assert_eq!(agent.kind, Some(orch_core::ClientKind::Agent));
        assert_eq!(
            agent.device.map(|d| d.as_str().to_owned()).as_deref(),
            Some("run-0123.a_b")
        );
    }

    fn key_stamp<'a>(id: Option<&'a str>, scope: Option<&'a str>) -> EdgeCredentials<'a> {
        EdgeCredentials {
            device: None,
            kind: Some("key"),
            api_key: id,
            scope,
            ..stamp("s")
        }
    }

    #[tokio::test]
    async fn a_key_is_the_person_cut_to_the_keys_scopes() {
        let edge = key_stamp(Some("key_a1"), Some("models chats:read chats:delete"));
        let principal = check(&edge, true, false).unwrap();
        assert_eq!(principal.user.as_str(), "s");
        let key = principal.edge_key.unwrap();
        assert_eq!(key.id.as_str(), "key_a1");
        assert_eq!(
            key.scopes.into_iter().collect::<Vec<_>>(),
            [EdgeKeyScope::Read, EdgeKeyScope::Delete]
        );
        assert_eq!(
            principal
                .key_scopes
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            [
                "agent.read",
                "artifact.read",
                "thread.delete",
                "thread.read"
            ]
        );
        assert!(principal.key_id.is_none());
        // a person's own request is not cut, whatever scope its token had
        let person = EdgeCredentials {
            scope: Some("chats:read"),
            ..stamp("s")
        };
        let person = check(&person, true, false).unwrap();
        assert!(person.edge_key.is_none() && person.key_scopes.is_none());
    }

    #[tokio::test]
    async fn a_key_is_refused_while_they_are_off_and_when_it_is_not_whole() {
        let good = key_stamp(Some("key_a1"), Some("chats:read"));
        assert!(run(good).await.is_err(), "off by default");
        assert!(check(&good, true, false).is_ok());
        for bad in [
            key_stamp(None, Some("chats:read")),
            key_stamp(Some(""), Some("chats:read")),
            key_stamp(Some("ak_1"), Some("chats:read")),
            key_stamp(Some("key_a1"), None),
            key_stamp(Some("key_a1"), Some("models usage:read")),
            // an id on a stamp of another kind: never the person
            EdgeCredentials {
                kind: Some("phone"),
                ..good
            },
            EdgeCredentials { kind: None, ..good },
        ] {
            assert!(check(&bad, true, false).is_err(), "{bad:?}");
            assert!(check(&bad, false, false).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn it_reads_no_bearer_and_wants_none() {
        let auth = auth();
        assert!(!auth.accepts_bearer() && !auth.accepts_dpop());
    }
}
