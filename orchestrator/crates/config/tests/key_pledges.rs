//! `keyPledges` (ADR 0141): absent, no API key is let in and the file renders as before; written, it needs the edge to say
//! which key calls, a leaf to sign with, and a gateway.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use support::{Fake, lines, load};

const MINIMAL: &str = "\
version: 1
database:
  url: { env: DATABASE_URL }
agents:
  file: agents.yaml
";
const EDGE: &str = "auth: { mode: edge }\n";
const JWT_SUB: &str = "auth: { mode: jwt, jwt: { issuer: 'https://idp.example/realms/main', audiences: [web], userClaim: sub } }\n";
const LEAF: &str =
    "leaf: { source: files, chainFile: /etc/leaf/chain.pem, keyFile: /etc/leaf/key.pem }\n";
const SECTION: &str = "keyPledges: { gateway: { url: 'http://gateway.internal:3013', audience: gateway.internal } }\n";

fn env() -> Fake {
    Fake::default().env("DATABASE_URL", "postgres://u:pw@db/orch")
}

#[test]
fn absent_they_are_off_and_nothing_renders() {
    let valid = load(MINIMAL, &env()).unwrap();
    assert_eq!(valid.config.key_pledges, None);
    let json = serde_json::to_value(valid.config.effective()).unwrap();
    assert!(json.get("keyPledges").is_none());
}

#[test]
fn they_need_the_edge_a_leaf_and_people_named_by_their_sub() {
    let both = JWT_SUB.replace("mode: jwt,", "mode: jwt_or_edge,");
    for auth in [EDGE, &both] {
        let ok = load(&format!("{MINIMAL}{auth}{LEAF}{SECTION}"), &env()).unwrap();
        let gateway = ok.config.key_pledges.unwrap().gateway;
        assert_eq!(gateway.audience, "gateway.internal");
    }
    let by_mail = both.replace("userClaim: sub", "userClaim: email");
    for (file, words) in [
        (format!("{MINIMAL}{JWT_SUB}{LEAF}{SECTION}"), "jwt_or_edge"),
        (format!("{MINIMAL}{EDGE}{SECTION}"), "leaf.source"),
        (format!("{MINIMAL}{by_mail}{LEAF}{SECTION}"), "userClaim"),
    ] {
        let errors = lines(load(&file, &env()));
        let named = errors
            .iter()
            .any(|l| l.contains("keyPledges") && l.contains(words));
        assert!(named, "{words}: {errors:?}");
    }
}

#[test]
fn limits_for_unattended_work_are_off_until_each_is_switched_on() {
    let of = |more: &str| {
        let section = SECTION.replace("{ gateway:", &format!("{{ {more}gateway:"));
        let file = format!("{MINIMAL}{EDGE}{LEAF}{section}");
        load(&file, &env()).unwrap().config
    };
    let off = of("");
    let json = serde_json::to_value(off.effective()).unwrap();
    assert_eq!(json["keyPledges"].as_object().unwrap().len(), 1);
    for (more, expected) in [
        ("", (false, false, false)),
        ("schedules: true, ", (true, false, false)),
        ("githubEvents: true, ", (false, true, false)),
        ("tasks: true, ", (false, false, true)),
    ] {
        let section = of(more).key_pledges.unwrap();
        let on = (section.schedules, section.github_events, section.tasks);
        assert_eq!(on, expected);
    }
}

#[test]
fn a_mistake_is_named_by_its_key() {
    let address = "http://gateway.internal:3013";
    let name = "audience: gateway.internal";
    for (good, bad, key) in [
        (address, "ftp://gateway.internal", "keyPledges.gateway.url"),
        (
            address,
            "https://u:p@gateway.internal",
            "keyPledges.gateway.url",
        ),
        (name, "audience: ' '", "keyPledges.gateway.audience"),
        (
            name,
            "audience: g, caFile: absent.pem",
            "keyPledges.gateway.caFile",
        ),
        (", audience: gateway.internal", "", "keyPledges.gateway"),
        ("{ gateway: {", "{ mode: on, gateway: {", "keyPledges"),
        (
            "{ gateway: {",
            "{ schedules: soon, gateway: {",
            "keyPledges",
        ),
    ] {
        let file = format!("{MINIMAL}{EDGE}{LEAF}{}", SECTION.replace(good, bad));
        let errors = lines(load(&file, &env()));
        let named = errors.iter().any(|l| l.contains(key));
        assert!(named, "{bad} should be refused naming {key}: {errors:?}");
    }
    let empty = lines(load(
        &format!("{MINIMAL}{EDGE}{LEAF}keyPledges: {{}}\n"),
        &env(),
    ));
    assert!(empty.iter().any(|l| l.contains("keyPledges")), "{empty:?}");
}
