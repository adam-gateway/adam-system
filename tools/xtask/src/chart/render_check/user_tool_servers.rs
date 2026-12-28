//! The tool servers people add themselves (`orchestrator.userToolServers`, ADR 0046).
//!
//! Off by default: no `userToolServers` key. On: the switch, and each optional key only when it is set.

use super::text::{all_in, config_of, lacks};
use super::{Chart, Plan, spec};

pub(super) fn plan(plan: &mut Plan, chart: &Chart) {
    let secrets = chart.file("tests/user-secrets.values.yaml");
    let servers = chart.file("tests/user-tool-servers.values.yaml");

    plan.require(spec(&[]));
    plan.check(
        "tool servers of people off (default): no section",
        spec(&[]),
        |out| lacks(out, "^    userToolServers:"),
    );

    let on = ["-f", secrets.as_str(), "-f", servers.as_str()];
    let on_with = |sets: &[&str]| spec(&[&on[..], sets].concat());
    plan.require(spec(&on));
    plan.check(
        "tool servers of people on: the switch, the name and the callback, and no key left empty",
        spec(&on),
        |out| {
            let cfg = config_of(out, "config.yaml");
            Ok(all_in(
                &cfg,
                &[
                    "^userToolServers:$",
                    "^  enabled: true$",
                    r#"^    clientName: "Example Chat"$"#,
                    r#"^    callbackUrl: "https://api\.example\.org/api/user-tool-servers/oauth/callback"$"#,
                ],
            )? && lacks(&cfg, "clientMetadataUrl:|^  egress:")?)
        },
    );
    plan.check(
        "tool servers of people on: a refused host is written",
        on_with(&[
            "--set",
            "orchestrator.userToolServers.egress.deny={bad.example.org}",
        ]),
        |out| {
            all_in(
                &config_of(out, "config.yaml"),
                &[
                    "^  egress:$",
                    "^    deny:$",
                    "^      - bad\\.example\\.org$",
                ],
            )
        },
    );
    for (words, desc, sets) in [
        (
            "orchestrator.userToolServers.enabled must be true or false",
            "a tool servers switch that is not a boolean",
            &["--set-string", "orchestrator.userToolServers.enabled=yes"][..],
        ),
        (
            "orchestrator.userToolServers.oauth.callbackUrl must be an https:// origin",
            "a callback on a path the orchestrator does not serve",
            &[
                "--set",
                "orchestrator.userToolServers.oauth.callbackUrl=https://api.example.org/back",
            ],
        ),
        (
            "orchestrator.userToolServers.oauth.clientMetadataUrl must be an https:// URL",
            "a client metadata document with no path",
            &[
                "--set",
                "orchestrator.userToolServers.oauth.clientMetadataUrl=https://api.example.org",
            ],
        ),
        (
            "orchestrator.userToolServers.egress.deny must be a list",
            "refused hosts that are no list",
            &["--set", "orchestrator.userToolServers.egress.deny=bad"],
        ),
    ] {
        plan.refused_says(words, desc, on_with(sets));
    }
}
