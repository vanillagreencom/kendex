# How do requests and decisions reach Jarvis?

You can speak to Jarvis in a terminal or through a configured voice or Slack connection. Repository agents send reports and questions through their own channels. A delivery receipt establishes delivery; Jarvis still has to read the message and act on it.

```mermaid
flowchart LR
    You[You] -->|terminal, voice or Slack| Jarvis[Jarvis]
    Agents[Repository agents] -->|reports and questions| Jarvis
    Jarvis -->|asks for a decision| You
    You -->|answers| Jarvis
```

## The channel

A direct conversation carries your request and Jarvis's reply. Slack needs its configured app and relay. Voice needs the consumer's voice connection.

The configured event source collects messages from the Jarvis home and declared machines and brings settled bursts to the session. Each source retains its delivery progress for restart. An unavailable source is reported as unavailable; silence alone establishes no agent's state.

## Questions and answers

A question keeps its options and answer together. Jarvis presents an agent's question to you and records your answer against that question. Receiving an answer, resolving a question and achieving the requested result are separate events.

A receipt or a delivery reaction cannot prove that Jarvis read or applied the answer. Completion still needs the evidence described in [Tasks](HIW-tasks.md). Jarvis records an answer it was waiting for in the same step that it writes the task's next action, records a hold or closes the task.

## A second machine

Jarvis main is the computer that runs Jarvis, the main long-running session. Jarvis Voice is the VGS voice session on any computer. A Jarvis satellite runs Jarvis Voice and the local console session, runs the standing watch loop when installed as a systemd user service, and forwards work that needs accounts, the fleet, the home repository or anything outside that computer to Jarvis main.

A Jarvis satellite handles local screen, files, apps and sign-in. It forwards a request that belongs on Jarvis main and tells you whether delivery succeeded or remains queued. The answer comes back in the conversation. The [Slack steering contract](../../slack/README.md#steering-contract) lists the exceptions that also appear in Slack. By default it forwards with no question. With `JARVIS_FORWARD_CONFIRM` on, it first asks you to say `forward` or `yes`.

A confirmation covers forwarding only. Neither path establishes the caller's identity or approves a reserved action on Jarvis main. Jarvis applies the action's own decision boundary.

When you turn on spoken approval and your console supports it, Jarvis can ask you to approve one named step in the conversation. Answer that question with a fresh yes or no, or choose on the screen. If you leave it unanswered, it moves to Slack at the deadline. Jarvis can also put a final answer only on the asking screen. [Spoken approval](../references/agent-reach.md#spoken-approval)

## Your choices

You choose the channels, declared machines, Jarvis main and report schedule. A connection or reach setting changes where messages can travel; your responsibility map still controls the actions they request.

## Related pages

[Delegation](HIW-delegation.md) explains the agents on those channels. [Sessions](HIW-sessions.md) explains recovery. [Tools](HIW-tools.md) explains action approval.
