//! The browser of cloud chats (`orchestrator.chatBrowser`, ADR 0154): off by default, and on, a pod that holds nothing and reaches the
//! public web only.

use super::text::{all_in, config_of, doc, lacks};
use super::{Plan, spec};

const ON: [&str; 2] = ["--set", "orchestrator.chatBrowser.enabled=true"];

pub(super) fn plan(plan: &mut Plan) {
    let on = |sets: &[&str]| spec(&[&ON[..], sets].concat());
    plan.check(
        "chat browser off (default): no key, no pod",
        spec(&[]),
        |out| lacks(out, "^    chatBrowser:|browser-runner"),
    );
    plan.check(
        "chat browser on: the orchestrator is told where the pod is",
        on(&[]),
        |out| {
            all_in(
                &config_of(out, "config.yaml"),
                &[
                    r"^chatBrowser:$",
                    r#"^  url: "http://.*-chat-browser\.[a-z-]+\.svc:8080"$"#,
                    "^  timeoutSecs: 45$",
                ],
            )
        },
    );
    plan.check(
        "chat browser on: the pod has no token, no secret and no right it does not need",
        on(&[]),
        |out| {
            let pod = &doc(out, "Deployment", "another-agentic-chat-browser");
            Ok(all_in(
                pod,
                &[
                    r#"command: \["/runner/browser-runner", "serve"\]"#,
                    "automountServiceAccountToken: false",
                    "enableServiceLinks: false",
                    "runAsNonRoot: true",
                    "readOnlyRootFilesystem: true",
                    "allowPrivilegeEscalation: false",
                    r#"drop: \["ALL"\]"#,
                    "type: RuntimeDefault",
                    "memory: 2Gi",
                    "type: Recreate",
                    "replicas: 1$",
                    r"obscura:0\.3\.0@sha256:8c6e2fb1",
                    r#"command: \["/browser-runner", "install", "/runner/browser-runner"\]"#,
                ],
            )? && lacks(pod, "secretKeyRef|secretName|envFrom|configMap|persistentVolumeClaim|serviceAccountName|stealth|allow-private")?)
        },
    );
    plan.check(
        "chat browser on: the orchestrator may call the pod, and the pod only DNS and the public web",
        on(&[]),
        |out| {
            all_in(
                &doc(out, "NetworkPolicy", "another-agentic-chat-browser"),
                &[
                    "^    - Egress$",
                    r"cidr: 0\.0\.0\.0/0",
                    r"^ +- 10\.0\.0\.0/8$",
                    r"^ +- 169\.254\.0\.0/16$",
                    r"^ +- fc00::/7$",
                    "port: 443$",
                    "component: orchestrator$",
                ],
            )
        },
    );
    for (words, desc, sets) in [
        (
            "orchestrator.chatBrowser.enabled needs networkPolicy.enabled",
            "chat browser with no policy around them",
            &["--set", "networkPolicy.enabled=false"][..],
        ),
        (
            "orchestrator.chatBrowser.places must be 1 to 16",
            "chat browser with no place",
            &["--set", "orchestrator.chatBrowser.places=0"],
        ),
        (
            "orchestrator.chatBrowser.timeoutSecs must be 42 to 50",
            "a call longer than an agent waits",
            &["--set", "orchestrator.chatBrowser.timeoutSecs=90"],
        ),
        (
            "orchestrator.chatBrowser.resources.limits needs cpu and memory",
            "chat browser with no limit",
            &["--set", "orchestrator.chatBrowser.resources.limits=null"],
        ),
        (
            "egressExcept and egressExceptV6 must name the private ranges",
            "a chat browser that may reach our own network",
            &["--set", "orchestrator.chatBrowser.egressExcept=null"],
        ),
    ] {
        plan.refused_says(words, desc, on(sets));
    }
}
