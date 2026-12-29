# Sub-agents

Each sub-agent the embedded agent starts is a child session (`child-sessions/v1`, ADR 0072). The client reports the sessions, and the orchestrator gives each one a thread under the chat, as it does for a remote agent. That thread's log holds the sub-agent's own steps, its words and its report.

- **Where it comes from.** The client reads `Engine::sessions`. A sub-agent that the model only claims to have started has no session, so it has no thread.
- **When it is read.** After a step of a session tool, the client reads twenty times in the first second. Then it reads every second while a session is open, and once before the run's last status. The client says a listing only when it changed. A read never holds up the run's own events: a stream that falls behind an ending run loses its last steps.
- **A quick sub-agent keeps its steps.** The engine says no step of a run that has ended, and a sub-agent has a thread to follow it only after the report. So the client subscribes to a new session's run before it reports it, and hands that subscription to the first stream that follows the run. At most 64 wait.
- **What can be lost.** What a sub-agent did before the client first read it, at most about 50 ms. Also what it did while the application was off or starting. See [live events](live.md).
- **Who writes to it.** Only the agent, when the session closes with its first round (`agentOnly`). For a session that stays open, the engine's listing does not say.
- **Not on the card.** A person can't start or close one through this client, so the card offers no helper.
