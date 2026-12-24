# Wingseat strategy

Started 2026-12-22. A living document.

## One line
Watch the AI agent working on your Mac from any browser, approve what matters, and take the mouse whenever you want.

## Who it is for
A developer who leaves Claude Code, Codex or another agent running on a Mac and walks away.

## Why it could win
| Alternative | What it already does | What it leaves open |
|---|---|---|
| Claude Code Remote Control, Codex in ChatGPT | Official phone approval | One vendor's agents each. No live screen or takeover found in their docs |
| Aglit (AGPL core), GOAT 2 (MIT) | Live desktop, approvals and takeover from a phone, several vendors' agents | GOAT does not ask by default. Aglit accepts an answer from another chat or a terminal ([sources](COMPETITORS.md#2026-12-23)) |
| freefall, Opensky, DeskDive | Agent controls the local desktop | No remote use found in README or issues. DeskDive's approval must be clicked on that PC |
| QuickDesk (MIT, about 700 stars) | Remote desktop with MCP | iOS/Android "coming"; no approval gate found in its README. Has a web client |
| TailRemote (AGPL, 13k stars) | Very fast browser remote desktop | Agents can install and diagnose it, not share the session. No outside PRs |
| Jump Desktop (proprietary) | Agents use its remote sessions while you watch and take over (beta) | No approval step found. Does not cover commands an agent runs by itself |
| RustDesk | General remote desktop | Not built around agents |

So phone approval alone is NOT the difference. Since December 2026 the shared session (live screen, approval, takeover, any agent) is not either: Aglit and GOAT 2 offer it. The difference is that the approval can be trusted: it is on from the start, sits on the agent's own hook, takes a yes only from a paired viewer, treats everything else as a no, and needs no account and no relay. The approval parts have [tests](THREAT_MODEL.md). Features that do not serve this wait.

## Principles
1. View-only by default. Control is a separate grant.
2. The agent can never approve itself. Approval comes only from a paired human device.
3. Human input always wins and pauses the agent.
4. No answer means no. A timeout is a denial.
5. Private network only (localhost, LAN, Tailscale). No relay, no account, no telemetry.
6. Use existing agents and existing WebRTC. Do not build an agent, a model harness or a WebRTC stack.
7. Never copy code from AGPL projects (TailRemote, RustDesk). Licence: Apache-2.0.

## Milestones
The first plan. What comes next is in the [roadmap](ROADMAP.md).

- **M0, prove it:** Mac screen in a browser with measured latency; mouse and keyboard; one approval round trip from Claude Code. Throwaway quality is fine for the UI, not for the safety gate.
- **M1, usable daily:** pairing by QR, device list and revoke, reconnect, Stop, takeover, action log, permission walkthrough, signed app.
- **M2, launch:** 30-second demo, one-command install, README with measured numbers, Codex support, Face ID (WebAuthn) for approvals.
- **Not planned:** Windows host, audio, file transfer. Others do these well. A Linux host only if people who use the gate ask for it.

## Go / no-go after M0
Continue only if all hold; otherwise rethink before M1.
- Capture-to-display latency on LAN, median 100 ms or less, measured and reproducible.
- Text readable on an iPhone screen.
- Approval works from the phone, and refusing, timing out or disconnecting blocks the action.
- Hands-on check finds nobody already doing the shared session well.

## Risks
- Anthropic or OpenAI adds screen takeover. Answer: vendor-neutral, open source, ship early.
- Prompt injection from the screen. Answer: principles 1 to 4.
- Approval bypass: an agent with a shell can delete a file without touching our tools. The gate must sit on the agent's own permission hook too, and the README must say what is not covered.
