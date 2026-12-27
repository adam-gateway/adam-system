//! Quick commands (`orchestrator.commands`, ADR 0143): off by default, and on, a pod that holds nothing and reaches nothing.

use super::text::{all_in, config_of, doc, lacks};
use super::{Plan, spec};

const ON: [&str; 2] = ["--set", "orchestrator.commands.enabled=true"];

pub(super) fn plan(plan: &mut Plan) {
    let on = |sets: &[&str]| spec(&[&ON[..], sets].concat());
    plan.check(
        "quick commands off (default): no key, no pod",
        spec(&[]),
        |out| lacks(out, "^    commands:|command-runner"),
    );
    plan.check(
        "quick commands on: the orchestrator is told where the pod is",
        on(&[]),
        |out| {
            all_in(
                &config_of(out, "config.yaml"),
                &[
                    r"^commands:$",
                    r#"^  url: "http://.*-commands\.[a-z-]+\.svc:8080"$"#,
                    "^  timeoutSecs: 40$",
                ],
            )
        },
    );
    plan.check(
        "quick commands on: the pod has no token, no secret, no volume and no right it does not need",
        on(&[]),
        |out| {
            let pod = &doc(out, "Deployment", "another-agentic-commands");
            Ok(all_in(
                pod,
                &[
                    r#"command: \["/command-runner", "serve"\]"#,
                    "automountServiceAccountToken: false",
                    "enableServiceLinks: false",
                    "runAsNonRoot: true",
                    "readOnlyRootFilesystem: true",
                    "allowPrivilegeEscalation: false",
                    r#"drop: \["ALL"\]"#,
                    "type: RuntimeDefault",
                    "memory: 1Gi",
                ],
            )? && lacks(pod, "secretKeyRef|secretName|envFrom|volumeMounts|serviceAccountName")?)
        },
    );
    plan.check(
        "quick commands on: the orchestrator may call the pod, and the pod may call nothing",
        on(&[]),
        |out| {
            all_in(
                &doc(out, "NetworkPolicy", "another-agentic-commands"),
                &[
                    "^    - Egress$",
                    r"^  egress: \[\]$",
                    "component: orchestrator$",
                ],
            )
        },
    );
    for (words, desc, sets) in [
        (
            "orchestrator.commands.enabled needs networkPolicy.enabled",
            "quick commands with no policy around them",
            &["--set", "networkPolicy.enabled=false"][..],
        ),
        (
            "orchestrator.commands.places must be 1 to 8",
            "quick commands with no place",
            &["--set", "orchestrator.commands.places=0"],
        ),
        (
            "orchestrator.commands.timeoutSecs must be 20 to 50",
            "a call longer than an agent waits",
            &["--set", "orchestrator.commands.timeoutSecs=90"],
        ),
        (
            "orchestrator.commands.resources.limits needs cpu and memory",
            "quick commands with no limit",
            &["--set", "orchestrator.commands.resources.limits=null"],
        ),
    ] {
        plan.refused_says(words, desc, on(sets));
    }
}
