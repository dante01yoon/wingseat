# Competitor log

Newest first. Facts from public pages, with the day we read them. We ran none of these apps, so "not found" means not found in what we read.

## 2026-12-23

**Two projects now offer what we called our difference: a live desktop on a phone, approvals, human takeover and more than one vendor's agent.**

| | Aglit | GOAT 2 |
|---|---|---|
| Source | [README](https://github.com/Aglit-AI/aglit), [docs](https://aglit.ai/docs), [launch post](https://dev.to/allen_wang/how-we-built-an-open-core-remote-desktop-that-ai-agents-and-people-share-4m33) | [README](https://github.com/goat-si/goat), [PR 6161](https://github.com/goat-si/goat/pull/6161) |
| Age and size | Repository created 2026-12-22, 10 stars | Created 2026-10-10, 223 stars |
| Live desktop and takeover from a phone | Yes, app or browser | Yes since PR 6161, merged 2026-12-16. It says agents are blocked while a person has control, and local input wins |
| Agents | Claude Code and Codex through a skill, any model | Claude Code, Codex, Cursor, OpenCode and others |
| Hosts | Apple silicon Mac, Windows x64 | macOS, Windows, Linux |
| Licence | AGPL-3.0 core, Apache-2.0 clients, commercial `ee/`. Never read its code | MIT |
| Account and network | Account and an encrypted relay for hosted use. Self-hosting on Tailscale is in preview | No hub: direct, or a self-hosted relay |
| Does it ask by default? | [Yes, it seems](https://aglit.ai/docs/index.md): "Team Autopilot", which skips the question for eligible requests, starts off | **No.** A new thread starts with [full access](https://github.com/goat-si/goat/blob/345e93230adafb425d93c18e5958082a7399f298/crates/goat2-host-core/src/core/commands/create.rs#L311-L328), which for Claude Code is [`BypassPermissions`](https://github.com/goat-si/goat/blob/345e93230adafb425d93c18e5958082a7399f298/crates/goat2-engine-claude/src/launch.rs#L84-L91). An approval mode can be chosen |
| Who can say yes? | "A chat cannot approve its own request: answer it from another chat, a terminal or the Console" | Not checked |
| No answer | Not found for tool requests | Not checked |

Smaller changes:

- [remote-hands](https://github.com/ratnam1510/remote-hands) (MIT, 0 stars, last push 2026-10-09): Chrome tab frames and approvals on a phone through Cloudflare. A timeout is a denial. A browser tab, not the desktop.
- Claude: [Dispatch has been retired](https://support.claude.com/en/articles/13947068-assign-tasks-to-claude-from-anywhere-in-cowork). [Remote Control](https://code.claude.com/docs/en/remote-control) for Claude Code stays. No live screen or takeover found.
- ChatGPT: [Codex on mobile](https://learn.chatgpt.com/docs/mobile) approves and denies commands. No live screen or takeover found.
- freefall 0.3.1, Opensky 0.9.10 to 0.9.12 and DeskDive: mostly fixes. DeskDive's MCP can be registered in Claude Code and Codex. No remote screen found.
- Stars since 2026-12-22: TailRemote 13,401 to 15,359, freefall 39,800 to 41,834, Opensky 7,325 to 7,904, DeskDive 5,248 to 5,911, RustDesk 136,948 to 137,274, QuickDesk 675 to 679.

**What it means.** The combination is no longer ours alone. What we can still show, with tests, is narrower: the approval sits on the agent's own hook, everything but a clear yes is a no, and it needs no account and no relay. From GOAT's source (MIT) and Aglit's docs, neither promises all of that: GOAT does not ask unless told to, and Aglit lets a request be answered from another chat or a terminal. Both do far more than we do in every other respect: more hosts, native apps, more agents. We have not run either, and both change daily.
