//! Notifications (`orchestrator.push`).
//!
//! Off by default: no `push` key and no property asked of the AWS secret. On: the section with its two
//! keys as files of the orchestrator's Secret, and only beside the store that seals the addresses.

use super::text::{all_in, config_of, doc, lacks, plain_secret_in_config};
use super::{Chart, Plan, spec};

pub(super) fn plan(plan: &mut Plan, chart: &Chart) {
    let secrets = chart.file("tests/user-secrets.values.yaml");
    let push = chart.file("tests/push.values.yaml");

    plan.require(spec(&[]));
    plan.check(
        "notifications off (default): no section and no property anywhere in the render",
        spec(&[]),
        |out| {
            lacks(
                out,
                "^    push:|push-address|push-vapid|push_address|push_vapid",
            )
        },
    );

    let on = ["-f", secrets.as_str(), "-f", push.as_str()];
    let on_with = |sets: &[&str]| spec(&[&on[..], sets].concat());
    plan.require(spec(&on));
    plan.check(
        "notifications on: the section names both keys as files, and the contact",
        spec(&on),
        |out| {
            let cfg = &config_of(out, "config.yaml");
            Ok(all_in(
                cfg,
                &[
                    "^push:$",
                    r"^  addressKey: \{ file: /run/secrets/orchestrator/push-address-key \}$",
                    r"^    vapidPrivateKey: \{ file: /run/secrets/orchestrator/push-vapid-private-key \}$",
                    r#"^    subject: "mailto:operator@example\.org"$"#,
                ],
            )? && plain_secret_in_config(cfg)?.is_empty())
        },
    );
    plan.check(
        "notifications on: each key comes from its own AWS property and is mounted as a file",
        spec(&on),
        |out| {
            Ok(all_in(
                &doc(out, "ExternalSecret", "another-agentic-orchestrator"),
                &[
                    "^    - secretKey: push-address-key$",
                    "^        property: push_address_key$",
                    "^    - secretKey: push-vapid-private-key$",
                    "^        property: push_vapid_private_key$",
                ],
            )? && all_in(
                &doc(out, "Deployment", "another-agentic-orchestrator"),
                &[
                    "^                path: push-address-key$",
                    "^                path: push-vapid-private-key$",
                ],
            )?)
        },
    );
    refusals(plan, &on_with);
}

/// What the render refuses, so that no such configuration reaches an orchestrator that exits with 78.
fn refusals(plan: &mut Plan, on_with: &dyn Fn(&[&str]) -> super::Spec) {
    for (words, desc, sets) in [
        (
            "orchestrator.push.enabled must be true or false",
            "a notifications switch that is not a boolean",
            &["--set-string", "orchestrator.push.enabled=yes"][..],
        ),
        (
            "orchestrator.push needs the secrets section",
            "notifications with nowhere to seal an address",
            &["--set", "orchestrator.userSecrets.enabled=false"],
        ),
        (
            "orchestrator.push needs addressKeyProperty",
            "notifications without the key of the digests",
            &["--set", "orchestrator.push.addressKeyProperty="],
        ),
        (
            "orchestrator.push.webPush needs vapidPrivateKeyProperty",
            "notifications without the VAPID key",
            &[
                "--set",
                "orchestrator.push.webPush.vapidPrivateKeyProperty=",
            ],
        ),
        (
            "they are two keys",
            "one property for both keys",
            &[
                "--set",
                "orchestrator.push.webPush.vapidPrivateKeyProperty=push_address_key",
            ],
        ),
        (
            "orchestrator.push.webPush.subject must be a mailto: or https: URI",
            "a contact that is no URI",
            &["--set", "orchestrator.push.webPush.subject=operator"],
        ),
    ] {
        plan.refused_says(words, desc, on_with(sets));
    }
}
