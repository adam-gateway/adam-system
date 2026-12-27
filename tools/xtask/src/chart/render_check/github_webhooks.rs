//! The events of people's own GitHub Apps (`orchestrator.webhooks.githubApps`, ADR 0136): off by default; on, the section
//! with the pod's projected token and one more caller of the API port, and refused where it could not work.

use super::text::{all_in, config_of, doc, lacks, plain_secret_in_config};
use super::{Chart, Plan, spec};

pub(super) fn plan(plan: &mut Plan, chart: &Chart) {
    let provisioner = chart.file("tests/provisioner.values.yaml");
    let identity = chart.file("tests/provisioner-identity.values.yaml");
    let on = chart.file("tests/github-webhooks.values.yaml");
    let files = [
        "-f",
        provisioner.as_str(),
        "-f",
        identity.as_str(),
        "-f",
        on.as_str(),
        "--set",
        "orchestrator.webhooks.githubApps.openbao.caFile=/etc/orchestrator-ca/openbao/ca.crt",
    ];
    let with = |sets: &[&str]| spec(&[&files[..], sets].concat());

    plan.require(spec(&[]));
    plan.check(
        "GitHub webhooks off (default): no surface, section or caller",
        spec(&[]),
        |out| lacks(out, "webhook-github-apps|githubApps|hookCallers"),
    );
    plan.require(spec(&files));
    plan.check(
        "GitHub webhooks on: the section as given, with the pod's projected token, and no secret",
        spec(&files),
        |out| {
            let cfg = &config_of(out, "config.yaml");
            Ok(all_in(
                cfg,
                &[
                    "^    - webhook-github-apps$",
                    "^webhooks:$",
                    "^    address: https://openbao.another.svc:8200$|^      address: https://openbao.another.svc:8200$",
                    "authRole: orchestrator-github-webhooks$",
                    "caFile: /etc/orchestrator-ca/openbao/ca.crt$",
                    "serviceAccountTokenFile: /var/run/secrets/provisioner-openbao/token$",
                    "startsPerHour: 5$",
                ],
            )? && plain_secret_in_config(cfg)?.is_empty())
        },
    );
    plan.check(
        "GitHub webhooks on: the API port admits the gateway that brings them",
        spec(&files),
        |out| {
            all_in(
                &doc(out, "NetworkPolicy", "another-agentic-orchestrator"),
                &[
                    r#"kubernetes.io/metadata.name: "gateway-system""#,
                    "gateway.example/name: public",
                ],
            )
        },
    );
    for (words, desc, sets) in [
        (
            "orchestrator.webhooks.githubApps.openbao.address must be an https:// URL",
            "webhook secrets read over http",
            &[
                "--set",
                "orchestrator.webhooks.githubApps.openbao.address=http://openbao.another.svc:8200",
            ][..],
        ),
        (
            "orchestrator.webhooks.githubApps.openbao.authRole is required",
            "webhook secrets with no role to read them",
            &[
                "--set",
                "orchestrator.webhooks.githubApps.openbao.authRole=",
            ],
        ),
        (
            "openbao.serviceAccountTokenFile is the chart's to write",
            "a token file the pod does not have",
            &[
                "--set",
                "orchestrator.webhooks.githubApps.openbao.serviceAccountTokenFile=/token",
            ],
        ),
        (
            "orchestrator.webhooks.githubApps.openbao.caFile is",
            "a CA file for the webhook secrets that no caBundles entry mounts",
            &[
                "--set",
                "orchestrator.webhooks.githubApps.openbao.caFile=/etc/orchestrator-ca/none.crt",
            ],
        ),
        (
            "networkPolicy.hookCallers is set without webhook-github-apps",
            "a gateway let in with no webhook to bring",
            &["--set", "orchestrator.surfaces={agui,thread-tools}"],
        ),
        (
            "orchestrator.webhooks.githubApps is set without webhook-github-apps",
            "webhook settings nothing reads",
            &[
                "--set",
                "orchestrator.surfaces={agui,thread-tools}",
                "--set-json",
                "networkPolicy.hookCallers=[]",
            ],
        ),
        (
            "networkPolicy.hookCallers[0] must have a namespace name and matchLabels",
            "a gateway with no labels",
            &[
                "--set-json",
                r#"networkPolicy.hookCallers=[{"namespace":"gateway-system"}]"#,
            ],
        ),
    ] {
        plan.refused_says(words, desc, with(sets));
    }
    for (words, desc, files) in [
        (
            "webhook-github-apps needs orchestrator.provisioner.url",
            "GitHub webhooks with no platform to ask",
            &[][..],
        ),
        (
            "orchestrator.webhooks.githubApps.openbao is required",
            "GitHub webhooks with no place to read their secrets",
            &["-f", provisioner.as_str()],
        ),
    ] {
        plan.refused_says(
            words,
            desc,
            spec(
                &[
                    files,
                    &["--set", "orchestrator.surfaces={agui,webhook-github-apps}"],
                ]
                .concat(),
            ),
        );
    }
}
