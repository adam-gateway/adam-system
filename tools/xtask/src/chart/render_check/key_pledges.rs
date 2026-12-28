//! API keys in a person's chats (`orchestrator.keyPledges`): off by default and then not in the render; on, the section as
//! given with its CA file mounted, and refused where the orchestrator would not start.

use super::text::{all_in, config_of, doc, lacks, plain_secret_in_config};
use super::{Chart, Plan, spec};

pub(super) fn plan(plan: &mut Plan, chart: &Chart) {
    let edge = chart.file("tests/edge-stamp.values.yaml");
    let on = chart.file("tests/key-pledges.values.yaml");
    let bff_only = chart.file("tests/bff-only.values.yaml");
    let files = [
        "-f",
        bff_only.as_str(),
        "-f",
        edge.as_str(),
        "-f",
        on.as_str(),
    ];
    let with = |sets: &[&str]| spec(&[&files[..], sets].concat());

    plan.require(spec(&[]));
    plan.check(
        "API keys for chats off (default): no key anywhere in the render",
        spec(&[]),
        |out| lacks(out, "keyPledges"),
    );
    plan.require(spec(&files));
    plan.check(
        "API keys for chats on: the section is the value as given, holds no secret, and its CA file is mounted from caBundles",
        spec(&files),
        |out| {
            let cfg = &config_of(out, "config.yaml");
            Ok(all_in(
                cfg,
                &[
                    "^keyPledges:$",
                    "^  gateway:$",
                    "^    url: https://gateway.example:8443$",
                    "^    audience: gateway.example$",
                    "^    caFile: /etc/orchestrator-ca/gateway/ca.crt$",
                ],
            )? && plain_secret_in_config(cfg)?.is_empty()
                && all_in(
                    &doc(out, "Deployment", "another-agentic-orchestrator"),
                    &[r#"mountPath: "/etc/orchestrator-ca/gateway/ca.crt""#],
                )?)
        },
    );
    for (words, desc, sets) in [
        (
            "orchestrator.keyPledges.gateway.url must be an http:// or https:// URL",
            "a gateway address for API keys that is neither http nor https",
            &[
                "--set",
                "orchestrator.keyPledges.gateway.url=ftp://gateway.example",
            ][..],
        ),
        (
            "orchestrator.keyPledges.gateway.audience is required",
            "a gateway for API keys with no audience",
            &["--set", "orchestrator.keyPledges.gateway.audience="],
        ),
        (
            "orchestrator.keyPledges.schedules must be true or false",
            "a switch for signed schedules that is a word",
            &["--set-string", "orchestrator.keyPledges.schedules=on"],
        ),
        (
            "orchestrator.keyPledges.tasks must be true or false",
            "a switch for people's tasks that is a word",
            &["--set-string", "orchestrator.keyPledges.tasks=on"],
        ),
        (
            "orchestrator.keyPledges needs auth.userClaim: sub",
            "API keys for chats with people keyed by e-mail",
            &["--set", "auth.userClaim=email"],
        ),
        (
            "orchestrator.keyPledges needs orchestrator.leaf.enabled",
            "API keys for chats with no leaf to sign with",
            &["--set", "orchestrator.leaf.enabled=false"],
        ),
        (
            "orchestrator.keyPledges.gateway.caFile is",
            "a CA file for API keys that no caBundles entry mounts",
            &["--set-json", "orchestrator.provisioner.caBundles=[]"],
        ),
    ] {
        plan.refused_says(words, desc, with(sets));
    }
    plan.refused_says(
        "orchestrator.keyPledges needs auth.mode jwt_or_edge or edge",
        "API keys for chats without the edge that checks them",
        spec(&["-f", &on]),
    );
    // Without the values file: its CA bundle would be refused first.
    for (words, desc, set) in [
        (
            "orchestrator.keyPledges must be a map",
            "API keys for chats that are not a map",
            "orchestrator.keyPledges=on",
        ),
        (
            "orchestrator.keyPledges.gateway is required",
            "API keys for chats without a gateway",
            "orchestrator.keyPledges.other=1",
        ),
    ] {
        plan.refused_says(
            words,
            desc,
            spec(&["-f", &bff_only, "-f", &edge, "--set", set]),
        );
    }
}
