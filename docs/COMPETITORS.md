# Competitor log

Newest first. Facts from public pages, with the day we read them. We ran none of these apps, so "not found" means not found in what we read.

## 2026-12-28

**A third project offers the live desktop, approvals and takeover from a phone, and it needs no account. Claude Code's own Remote Control can notify the phone when a permission prompt waits. We cannot.**

| | hsocial | Helix |
|---|---|---|
| Source | [README](https://github.com/honestTai/hsocial), [agents](https://github.com/honestTai/hsocial/blob/main/docs/en/harnesses.md) | [README](https://github.com/toolsmith-dev/helix) |
| Age and size | Created 2026-12-23, 10 stars | Created 2026-12-12, 6 stars |
| Live screen and takeover | The real desktop of a Mac or Windows PC, from an iPhone (TestFlight beta) | A virtual display on a Linux host, from a browser or phone. View-only until **Take Control** |
| Agents | Claude Code, Codex and others | Claude Code, Codex and others |
| Account and network | No account. LAN, Tailscale, a self-hosted relay, or since 0.7.8 its own free relay | Self-hosted, paired by QR code |
| Who asks? | Its workbench handles requests an agent forwards. "An external CLI can run tools under its own local policies" | Approve once, per session, per project or globally |
| No answer | Not found | Not found |
| Licence | AGPL-3.0. Never read its code | MIT |

Official apps:

- Claude: [Remote Control](https://code.claude.com/docs/en/remote-control#mobile-push-notifications) can push to the phone for permission prompts and questions, once you turn that on. A forwarded permission prompt stays open until it is answered. We did not record this on 2026-12-23, so we do not know if it is new. Still no live screen or takeover found. The [changelog](https://code.claude.com/docs/en/changelog) for 2.1.354 to 2.1.358 has only fixes on these topics.
- ChatGPT: [Codex on mobile](https://learn.chatgpt.com/docs/mobile) approves and denies as before. No live screen or takeover found.

Changes in what we follow:

- GOAT 2 released [0.1.0](https://github.com/goat-si/goat2-releases/releases/tag/goat2-v0.1.0) on 2026-12-27. A new thread [still starts with full access](https://github.com/goat-si/goat/blob/14b7f8f9d9a65fa39e5b91981edc62a15ea6fdd1/crates/goat2-host-core/src/core/commands/create.rs#L345-L350).
- TailRemote [2.5.0 and 2.5.1](https://github.com/LewisOrton/tailremote/releases): HDR, native apps, better Korean input. Nothing about agents found.
- DeskDive [0.5.0 to 0.5.2](https://github.com/lymvista/DeskDive/releases): starts Claude Code, Codex and others itself. Its confirmation still needs a click on that PC.
- freefall [0.3.2](https://github.com/walidboulanouar/freefall/releases/tag/v0.3.2): "A confirmation was missing on some actions and is now fixed." Opensky 0.9.13 to 0.9.19: fixes.
- [GlidePilot](https://github.com/AdilTajdar4/glidepilot) (MIT, 0 stars, created 2026-12-25): its own agent, with the desktop, approvals and Stop on a phone. No answer is a refusal. Not for Claude Code or Codex.
- [claude-code-desktop-remote](https://github.com/Woo0ood/claude-code-desktop-remote) (MIT, 5 stars): Claude Code approvals and push notifications in a browser, without a screen.
- Stars since 2026-12-23: TailRemote 15,363 to 19,154, freefall 41,835 to 45,971, Opensky 7,905 to 9,369, DeskDive 5,912 to 6,808, RustDesk 137,274 to 138,109, QuickDesk 679 to 688, GOAT 223 to 225, Aglit 10 to 11.

**What it means.** "No account" is no longer a difference: hsocial and Helix say the same. What we still found nowhere else is the whole of this: the question is on from the start, sits on the agent's own hook, only a paired viewer can say yes, and tests show that everything else is a no. Our largest gap is reaching the person. We have run none of these apps.

## 2026-12-24: remote desktops

| | Read | Notes |
|---|---|---|
| RustDesk 1.5.5, 137,419 stars | [Phones](https://rustdesk.com/blog/rustdesk-remote-control-android-ios/), [mobile guide](https://rustdesk.com/docs/en/manual/mobile/), [client](https://rustdesk.com/docs/en/client/), [settings](https://rustdesk.com/docs/en/self-host/client-configuration/advanced-settings/), [unattended access](https://rustdesk.com/blog/rustdesk-unattended-access-setup/), [pricing](https://rustdesk.com/pricing.html) | iPhone app that only controls, with a mouse and a touch mode. Its [public web client](https://rustdesk.com/web/) is a preview. A self-hosted one needs a paid plan where users × 10 + devices is at least 400. The login screen is documented for Windows. Others offer [MCP bridges](https://glama.ai/mcp/servers/bnxnxhaldb) to it; we found none in its own docs |
| TailRemote 2.4.0, 16,201 stars | [README](https://github.com/LewisOrton/tailremote), [docs](https://tailremote.com/docs), [agent skill](https://tailremote.com/SKILL.md) | Any browser, with a QR code. Virtual displays, remote unlock, sound, files by drag and drop, a mode for slow networks. Notarized. Its skill lets an agent install and diagnose it, not use the screen |
| Jump Desktop | [Home](https://jumpdesktop.com/), [plans](https://jumpdesktop.com/pricing-plans.html) | "Mission Control" (beta): an agent uses up to 8 computers through an MCP server, you watch and click Take control. That covers what the agent does through Jump, not the commands Claude Code runs by itself. No approval step found. Connections without its cloud, and keeping a host awake, are in the top plan |
| Chrome Remote Desktop | [Computer](https://support.google.com/chrome/answer/1649523?hl=en&co=GENIE.Platform%3DDesktop), [iPhone](https://support.google.com/chrome/answer/1649523?hl=en&co=GENIE.Platform%3DiOS) | Phones need the app. With a Mac, touch mode is not available, only the trackpad. The Google account and the basic file transfer are from [RustDesk's comparison](https://rustdesk.com/blog/chrome-remote-desktop-alternative/), a competitor |

**What it means.** We lose to all four as a remote desktop, and should not try to win there. Jump Desktop is the one to watch: it already shows an agent's session live and lets a person take over. What none of them documents is making Claude Code or Codex ask before a command. The [roadmap](ROADMAP.md) takes from them only what the approval needs: being reached, a quick start and a picture that survives a bad network.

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
