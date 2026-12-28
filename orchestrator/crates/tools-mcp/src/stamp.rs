//! The person's stamp on the requests to one tool server (`toolServers[].personStamp`): the headers a service
//! behind the edge reads, with the thread's owner as the person.
//!
//! The stamp is no proof by itself: whoever reaches the server's port can write one, so the server's network
//! policy decides who may. What this module holds to is that the orchestrator never sends half of one: a stamp
//! that cannot be whole is [`ToolServerError::Misconfigured`], and nothing is sent.

use orch_core::{AccountId, AccountMember};
use orch_ports::{
    PROJECT_HEADER, STAMP_HEADERS, THREAD_HEADER, ToolServerEndpoint, ToolServerError,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

/// The `x-edge-kind` of a request this process makes: the orchestrator, for a person. It never says `phone` or
/// `web`: no device of the person's signed this request, and a service that wants one is to refuse it.
const KIND: &str = "orchestrator";

fn misconfigured(why: &str) -> ToolServerError {
    ToolServerError::Misconfigured(why.to_owned())
}

/// The stamp's headers for a request to `server`; none for a server that does not take the stamp.
///
/// # Errors
/// [`ToolServerError::Misconfigured`] when the endpoint names no person or no agent, names a person who is no
/// opaque account, or has a credential or a header that the stamp replaces.
pub(crate) fn headers(
    server: &ToolServerEndpoint,
) -> Result<Vec<(HeaderName, HeaderValue)>, ToolServerError> {
    if !server.person_stamp {
        return Ok(Vec::new());
    }
    if server.bearer.is_some() || server.signing.is_some() {
        return Err(misconfigured(
            "a server that takes the person's stamp takes no credential beside it",
        ));
    }
    if server.headers.iter().any(|(name, _)| {
        STAMP_HEADERS
            .iter()
            .chain([&PROJECT_HEADER, &THREAD_HEADER])
            .any(|h| name.eq_ignore_ascii_case(h))
    }) {
        return Err(misconfigured("a header of the person's stamp is set twice"));
    }
    let (Some(acting), Some(agent)) = (&server.acting_for, &server.acting_agent) else {
        return Err(misconfigured(
            "a stamped request is made for a person and by an agent, and has not both",
        ));
    };
    // The alphabet of an account: no blank, no control character, no `@`. An e-mail address is not the
    // subject the edge stamps, and `svc:` opens the name of a service.
    // What a member of an account does there is stamped as the edge does it: the person, and the account (ADR 0147).
    let member = AccountMember::parse(&acting.owner);
    let person = member.as_ref().map_or(&acting.owner, AccountMember::person);
    let person = AccountId::of_user(person)
        .ok()
        .filter(|account| !account.as_str().starts_with("svc:"))
        .ok_or_else(|| misconfigured("the thread's owner is not a subject the edge stamps"))?;
    let account = member
        .as_ref()
        .map_or(person.as_str(), AccountMember::account);
    let values = ["1", person.as_str(), account, KIND, agent.as_str()];
    let project = server.acting_project.map(|project| project.to_string());
    let thread = server.acting_thread.map(|thread| thread.to_string());
    STAMP_HEADERS
        .into_iter()
        .zip(values)
        .chain(project.as_deref().map(|id| (PROJECT_HEADER, id)))
        .chain(thread.as_deref().map(|id| (THREAD_HEADER, id)))
        .map(|(name, value)| {
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| misconfigured("the stamp is not one a request can carry"))?;
            // whose call it is: never in a log line
            value.set_sensitive(true);
            Ok((HeaderName::from_static(name), value))
        })
        .collect()
}

/// The stamp of a call the orchestrator makes for itself: it names a service, and no person.
pub(crate) fn own_stamp() -> HeaderMap {
    HeaderMap::from_iter(
        [
            ("x-edge-verified", "1"),
            ("x-edge-sub", "svc:orchestrator"),
            ("x-edge-kind", "svc"),
        ]
        .map(|(name, value)| {
            (
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            )
        }),
    )
}
