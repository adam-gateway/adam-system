//! What is kept (`orchestrator.retention`): whether agents erase their copies of deleted chats, off by default.

use super::text::{all_in, config_of, lacks};
use super::{Plan, spec};

pub(super) fn plan(plan: &mut Plan) {
    plan.check(
        "agents erase no copies (default): no retention key in the configuration",
        spec(&[]),
        |out| lacks(&config_of(out, "config.yaml"), "^retention:|agentCopies"),
    );
    plan.check(
        "agents erase their copies of deleted chats: the key is there and true",
        spec(&["--set", "orchestrator.retention.agentCopies=true"]),
        |out| {
            all_in(
                &config_of(out, "config.yaml"),
                &["^retention:$", "^  agentCopies: true$"],
            )
        },
    );
    plan.refused_says(
        "orchestrator.retention.agentCopies must be true or false",
        "a switch of the agents' copies that is not a boolean",
        spec(&["--set-string", "orchestrator.retention.agentCopies=yes"]),
    );
}
