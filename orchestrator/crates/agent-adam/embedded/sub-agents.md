# Sub-agents

Each sub-agent the embedded agent starts is a child session (`child-sessions/v1`, ADR 0072). The client reports the sessions, and the orchestrator gives each one a thread under the chat, as it does for a remote agent. That thread's log holds the sub-agent's own steps, its words and its report.

- **Where it comes from.** The client reads `Engine::sessions`. A sub-agent that the model only claims to have started has no session, so it has no thread.
- **When it is read.** Right after a step of a session tool, every second while a session is open, and before the run's last status. The client says a listing only when it changed.
- **Its steps are live events.** The engine replays only what a run said since it last changed state. A sub-agent that did steps before its thread followed it lacks those steps. See [live events](live.md).
- **Who writes to it.** Only the agent, when the session closes with its first round (`agentOnly`). For a session that stays open, the engine's listing does not say.
- **Not on the card.** A person can't start or close one through this client, so the card offers no helper.
