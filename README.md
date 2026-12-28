<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wordmark-dark.svg">
  <img src="docs/media/wordmark-light.svg" width="340" alt="Wingseat">
</picture>

### Your AI agent asks. You answer from your phone.

Run Claude Code or Codex on your Mac and walk away. Every command and edit stops until you allow it.<br>
See the live screen, take the mouse, or stop everything, from any browser.

<a href="https://github.com/dante01yoon/wingseat/actions/workflows/ci.yml"><img src="https://github.com/dante01yoon/wingseat/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-2f9e6e" alt="Apache-2.0"></a>
<img src="https://img.shields.io/badge/macOS-14%2B%20Apple%20silicon-181b20?logo=apple" alt="macOS 14 or later, Apple silicon">
<img src="https://img.shields.io/badge/works%20with-Claude%20Code%20%7C%20Codex-e0a030" alt="Works with Claude Code and Codex">
<img src="https://img.shields.io/badge/Rust-2024-b7410e?logo=rust" alt="Rust 2024">

[**Install**](#install) · [**Quick start**](#quick-start) · [How it works](#how-it-works) · [Safety](#safety) · [Compare](#compare) · [FAQ](#faq) · [Roadmap](docs/ROADMAP.md) · [Docs](#docs)

<img src="docs/media/hero.gif" width="800" alt="Claude Code asks to delete a folder. The request appears on the phone, and two taps allow it.">

</div>

## Why

An agent that works alone needs to run commands, and one of them will be the wrong one. Skipping permissions is a gamble. Sitting next to it defeats the point.

Wingseat puts you in the seat by the wing: not flying, but you see what is going on, and no command or edit runs without your yes.

<table>
<tr>
<td width="33%" valign="top"><img src="docs/media/icons/ask.svg" width="40" alt=""><br><b>It asks from the start</b><br>Commands, edits and MCP calls wait for you, whatever permission mode the agent runs in.</td>
<td width="33%" valign="top"><img src="docs/media/icons/deny.svg" width="40" alt=""><br><b>No answer means no</b><br>A timeout, a crash, nobody watching or a connection that stays lost all block the action.</td>
<td width="33%" valign="top"><img src="docs/media/icons/allow.svg" width="40" alt=""><br><b>Hard to allow by accident</b><br>You scroll to the end of the request, then tap twice. If the button moves, you start over.</td>
</tr>
<tr>
<td width="33%" valign="top"><img src="docs/media/icons/takeover.svg" width="40" alt=""><br><b>Take over any time</b><br>The agent pauses while you use the mouse and keyboard, with a trackpad made for one thumb.</td>
<td width="33%" valign="top"><img src="docs/media/icons/stop.svg" width="40" alt=""><br><b>Stop that stops</b><br>One tap pauses. The second ends the agent and the command it is running.</td>
<td width="33%" valign="top"><img src="docs/media/icons/private.svg" width="40" alt=""><br><b>Your network only</b><br>LAN or Tailscale. No account, no relay, no telemetry, no app on the phone.</td>
</tr>
</table>

## See it

<table>
<tr>
<td width="33%" align="center"><img src="docs/media/takeover.gif" alt="Taking control on the phone, moving the pointer and typing"><br><b>Take over</b><br><sub>Point, click and type, in Korean too</sub></td>
<td width="33%" align="center"><img src="docs/media/stop.gif" alt="One tap on Stop pauses the agent, the second ends it"><br><b>Stop</b><br><sub>Pause first, then end</sub></td>
<td width="33%" align="center"><img src="docs/media/no-answer.gif" alt="The connection drops. The request waits two minutes for the phone and is then denied"><br><b>Nobody there</b><br><sub>Waits two minutes, then no</sub></td>
</tr>
</table>

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/dante01yoon/wingseat/main/scripts/install.sh | sh
```

You need a Mac with Apple silicon, macOS 14 or later, and Claude Code 2.1.332 or Codex 0.177.4 or later.

> [!NOTE]
> The build is **not notarized by Apple**. macOS [still ran it](docs/DESIGN.md#release) on the Mac we tried, because it came through `curl` and not through a browser. [The script](scripts/install.sh) compares the download with its checksum, uses no sudo, and does not touch your shell's files. To undo it, run `rm ~/.local/bin/wingseat`.

<details>
<summary>Build from source instead</summary>

With Rust 1.91 or later:

```sh
git clone https://github.com/dante01yoon/wingseat && cd wingseat
./scripts/build.sh      # then use target/release/wingseat
```

</details>

## Quick start

**1. Check your Mac.** This names any missing permission and how to fix it. The app you start Wingseat from, such as Terminal, needs Screen Recording, and Accessibility for `--control`.

```sh
wingseat doctor
```

**2. Start the host.** It prints a link that works once. For a phone, use your Mac's Tailscale address, which `wingseat doctor` tells you:

```sh
wingseat host --control --listen 100.x.y.z:7878
```

**3. Open the link** on your phone: point its camera at the QR code below the link. The code needs a terminal of about 41 columns and 22 rows.

**4. Start the agent** in a different terminal app:

```sh
wingseat claude -p "clean up the build directory"
```

The first request is on your phone.

### Commands

| Command | What it does |
|---|---|
| `wingseat host` | Shows the screen, on this Mac only |
| `wingseat host --control` | Also lets the viewer use the mouse and keyboard |
| `wingseat host --pause-on-local-input` | Also pauses the agent when someone uses the Mac's own mouse or keyboard, until you hand back on the phone. Not useful if you work on that Mac meanwhile |
| `wingseat host --listen IP:PORT` | Lets another device on your LAN or tailnet connect |
| `wingseat claude …` | Claude Code behind the gate. Arguments go to it |
| `wingseat codex …` | Codex behind the gate. [Only some arguments](docs/DESIGN.md#codex-the-same-hook-fewer-guarantees) are passed on; `resume` and `--cd` are not |
| `wingseat doctor` | Checks permissions, agents and hooks |

### On the phone

| Do this | On the Mac |
|---|---|
| Slide | The pointer moves |
| Tap | Click |
| Tap, then slide | Drag |
| Two fingers | Scroll |
| Two-finger tap | Right click |
| Pinch | Zoom the picture |
| **Touch** | Tap things directly instead |
| **Type** | Opens the keyboard |
| **⌘** | Waits for the next key, and offers copy and paste |
| The list at the top | Another display, if the Mac has more than one |

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/how-dark.svg">
  <img src="docs/media/how-light.svg" width="960" alt="The agent's hook asks the gate in the Wingseat host. The host shows the request and the live screen in your phone's browser. Only an Allow from there lets the action run.">
</picture>

Both agents can ask a hook before they use a tool. Wingseat is that hook. It asks the host, and the host asks you. The agent's own connection has no message that could approve anything.

<details>
<summary><b>What changes for the agent</b></summary>

Claude Code can read files freely. Codex reads with shell commands, so it asks for those too. Everything else waits for you, whatever permission mode the agent runs in. If you deny, or do not answer within two minutes, the action does not run.

Two things work differently from starting the agent yourself, because [what you approve must be what runs](docs/THREAT_MODEL.md#what-is-approved-is-what-runs):

- Claude Code keeps your `CLAUDE.md` but not your settings, skills, plugins or MCP servers. Add MCP servers with `--mcp-config`.
- Codex has no web search, image generation or memories, and approved commands start with an empty standard input.

</details>

<details>
<summary><b>The buttons in detail</b></summary>

- **Allow once** works after you have scrolled through the whole request, and takes two taps.
- **Take control**, or **Pause agent** without `--control`, holds every tool call until you hand back.
- **Stop** pauses the agent with the first tap. A second one, 0.4 to 5 seconds later, kills the agent and the command it is running, then ends the host. If you suspended the agent with Ctrl-Z, it ends when you bring it back with `fg`.
- **Ctrl-\** in the host's terminal forgets every paired device at once, for example when you lost your phone. The host has to be in the foreground there. The next link lets you back in.
- **Session** lists what the agent asked for, and the paired devices, which you can forget. The same list is in `~/.wingseat/actions.jsonl`. Of a shell command it keeps only a plain program name and a hash.

</details>

<details>
<summary><b>When the connection drops</b></summary>

If the connection drops, nothing can be allowed until the page is back, which it does by itself. Requests wait for that same device, each for two minutes from when the agent asked, and none for longer than two minutes after you left. The host's terminal says until when. An Allow that had not gone through does not count: the request is there again, or it was denied. The agent stays paused if you had paused it, but you have to take control again.

If another device connects first, what waited for yours is denied. A reload works too if the page is on another device over Tailscale. A phone may reload a page that was long in the background. Do not open that address on the Mac through a proxy on another device: [the agent could read the stored secret](docs/THREAT_MODEL.md#coming-back-without-a-new-link). In a browser on the Mac itself, a reload needs the new link that the host prints. On another device over a LAN address, or if the `tailscale` command is missing, every interruption needs one, and what was waiting is denied at once. [Why](docs/THREAT_MODEL.md#coming-back-without-a-new-link).

</details>

## Safety

> [!WARNING]
> **Look at your phone every two minutes.** There are no notifications yet, so with the phone locked or in another app nothing tells you that the agent asks. Its requests wait for up to two minutes. Open the page again in that time, and they are there. If you stay away for longer, everything is denied until you return. [Notifications are next on the roadmap](docs/ROADMAP.md).
>
> **This needs Tailscale.** On a plain LAN address, or if the `tailscale` command is missing, the page cannot come back by itself. About 10 seconds after you lock the phone, what waits is denied, and you need a new link.
>
> **Keep a laptop's lid open.** Wingseat stops your Mac from falling asleep by itself while an agent runs. Closing the lid still puts it to sleep, and so does an empty battery.

> [!IMPORTANT]
> **An allowed command is not sandboxed.** It can do whatever you can. Agents started without `wingseat` are not gated, reading files never asks in Claude Code, and a phone left unlocked can approve. Read [what it does not protect against](docs/THREAT_MODEL.md#what-it-does-not-protect-against) before you rely on this.

| What we checked | Result |
|---|---|
| Random sessions against the gate in CI | 5,000 sessions, 0 actions let through that were not allowed ([method](docs/MEASUREMENTS.md#random-sessions)) |
| Deliberate bugs put into the gate and viewer checks | 63 of 63 noticed by a test |
| Real Claude Code and Codex: allow, deny, stop, crash, tricks | 16 of 16 scenarios pass |
| The phone page in Safari in the iOS Simulator | 25 of 25 scenarios pass |
| Pressing **Take control** until the agent is held, from another Mac over Tailscale | 46 to 57 ms, p95 |
| Screen to screen on a LAN, test pattern in Chrome | 85 to 87 ms, median |

[The scorecard](docs/SCORECARD.md) also lists what is **not** proven yet, such as how comfortable the controls are on a real iPhone.

## Compare

From public docs, and GOAT 2's source, on 2026-12-23 and 24. We did not run these apps, and they change quickly. [Sources](docs/COMPETITORS.md)

### With apps for AI agents

| | Wingseat | GOAT 2 | Aglit | Claude Code Remote Control |
|---|---|---|---|---|
| Asks before commands by default | ✅ | ❌ full access unless you change it | ✅ according to its docs | ✅ |
| Live desktop and takeover from a phone | ✅ | ✅ | ✅ | not found |
| More than one vendor's agent | ✅ 2 | ✅ many | ✅ many | ❌ |
| Works without an account | ✅ | ✅ no hub | hosted use needs one | ❌ |
| Windows host | ❌ | ✅ | ✅ | – |
| Native phone app | ❌ browser only | ✅ beta | ✅ | ✅ |
| Licence | Apache-2.0 | MIT | AGPL-3.0 core | proprietary |

Pick one of the others if you want many agents, many machines or Windows. Pick Wingseat if you want a small gate that is strict and easy to check.

### With remote desktops

| | Wingseat | RustDesk | TailRemote | Jump Desktop | Chrome Remote Desktop |
|---|---|---|---|---|---|
| Claude Code or Codex must ask before a command | ✅ | not found | not found | not found | not found |
| Taking control holds the agent's next command | ✅ | not found | not found | not found | not found |
| An agent can use the desktop itself | ❌ | not found | ❌ it can set up the app | ✅ beta | not found |
| From a phone's browser, no app | ✅ | preview, or a paid server plan | ✅ | ✅ | ❌ app |
| Works without an account | ✅ | ✅ | ✅ | ❌ | ❌ Google |
| Reaches the computer without a VPN | ❌ LAN or Tailscale | ✅ | ❌ LAN or a VPN | ✅ | ✅ |
| Computers you can control | Mac | Mac, Windows, Linux, Android | Mac, Windows, Linux | Mac, Windows, Linux | Mac, Windows, Linux |
| Sound | ❌ | ✅ | ✅ | ✅ | not found |
| File transfer | ❌ | ✅ | ✅ | not found | ✅ basic |
| Wakes or unlocks the Mac | ❌ keeps it awake while an agent runs | login screen, not checked on a Mac | ✅ | keeps it awake, top plan | not found |
| Licence | Apache-2.0 | AGPL-3.0 | AGPL-3.0 | proprietary | proprietary |

**As a remote desktop, all four do more than Wingseat.** If you only want your Mac's screen on another device, use one of them. Wingseat is for the moment an agent wants to do something and you are not at the desk. You can run it next to any of them.

What we do about our gaps, and which ones we leave alone, is in the [roadmap](docs/ROADMAP.md).

## FAQ

<details><summary><b>Claude Code already asks for permission. Why this?</b></summary>

If its own Remote Control on your phone is enough, use that. Wingseat adds the live screen and takeover, covers Codex with the same page, and needs no cloud account to reach your phone.
</details>

<details><summary><b>Does my screen leave my network?</b></summary>

Not through us. The picture goes from your Mac to your browser over your LAN or tailnet. Tailscale may relay its encrypted traffic when the two devices cannot connect directly. The agent still talks to its own provider as usual.
</details>

<details><summary><b>Can the agent approve itself?</b></summary>

Its connection to the host has no way to. But it runs as the same macOS user as the host, so this is not a wall against a hostile program on your Mac. The [threat model](docs/THREAT_MODEL.md) is specific about where the line is.
</details>

<details><summary><b>What if I lose my phone?</b></summary>

Press **Ctrl-\** in the host's terminal. Every paired device is forgotten at once.
</details>

<details><summary><b>Android? Windows? Linux?</b></summary>

The viewer is a web page, so any modern browser should do, but we have only tested Safari on iOS and Chrome. The host is macOS only.
</details>

<details><summary><b>Was this written with AI?</b></summary>

Yes, much of the initial code. The maintainer uses AI tools and is accountable for the result. Outside contributions must be written by a person, and [CONTRIBUTING.md](CONTRIBUTING.md#no-ai-generated-contributions) explains why.
</details>

## Docs

| | |
|---|---|
| [Threat model](docs/THREAT_MODEL.md) | What is protected, what is not, and the test for each promise |
| [Design](docs/DESIGN.md) | Why it works the way it does |
| [Measurements](docs/MEASUREMENTS.md) | Every number, with its method |
| [Scorecard](docs/SCORECARD.md) | What we want to be best at, and what is unproven |
| [Roadmap](docs/ROADMAP.md) | What is missing, in the order we fix it |
| [Strategy](docs/STRATEGY.md) | What this is, and what we will not build |

<details>
<summary><b>Run the tests</b></summary>

```sh
cargo test                       # the gate, the network checks and the real hook binary
node --test web/*.test.js
npm --prefix bench install
node --test scripts/install.test.mjs   # the installer, after cargo build --release
node bench/agents.mjs            # real Claude Code and Codex: allow, deny, stop, host killed, tricks
node bench/phone.mjs             # touch, typing, layout, two-tap approval, reconnecting, in a pretend iPhone
node bench/ios.mjs               # the same and more in Safari in the iOS Simulator, with real touches and keyboards
node bench/away.mjs              # a phone that loses its connection while a request waits; --too-long takes two minutes
node bench/away-remote.mjs       # the same over Tailscale, with a frozen browser on another Mac
node bench/reload.mjs            # what a reload does; --view on another device
node bench/mutants.mjs           # breaks the gate and the viewer checks in 63 ways; a test must notice each
node bench/approval.mjs          # how fast a request arrives and a pause takes hold
node bench/local.mjs             # how fast someone at the Mac pauses the agent, only when the Mac has been idle; --by-hand while you use it
node bench/latency.mjs           # latency with a test pattern; --screen for the real display
node bench/link.mjs              # taps and picture over a slow link that it simulates; the file says which build it needs
node bench/input.mjs             # moves the real cursor, only when the Mac has been idle
node bench/displays.mjs          # clicks on displays that it makes up. Takes the whole Mac, so CI runs it
```

No test needs a permission except `latency.mjs --screen`, `input.mjs`, `local.mjs`, `displays.mjs` and `ios.mjs`. `ios.mjs` also needs Xcode with an iOS runtime.

</details>

<details>
<summary><b>Find your way around the code</b></summary>

| File | What it owns |
|---|---|
| `src/gate.rs` | Every approval decision. No I/O. Start here |
| `src/viewer.rs`, `src/auth.rs`, `src/tailscale.rs` | The human's channel: page, WebSocket, pairing, devices |
| `src/agent.rs`, `src/hook.rs` | The agent's channel: socket and hook |
| `src/awake.rs` | Keeping the Mac awake |
| `src/qr.rs` | The pairing link as a QR code |
| `src/launch.rs`, `src/claude.rs`, `src/codex.rs`, `src/process.rs` | Starting an agent with the gate in place, and ending it |
| `src/card.rs`, `src/log.rs` | What an approval shows, and what is kept of it |
| `src/doctor.rs` | `wingseat doctor` |
| `src/media/` | Capture, H.264 encoding, WebRTC |
| `src/input.rs`, `src/keys.rs` | Mouse and keyboard |
| `web/` | The viewer page. No build step. `cards.js` is the approval, `connection.js` the way back, `touch.js` the fingers, `typing.js` the on-screen keyboard, `view.js` which part of the Mac you see |

</details>

## Contributing

Bug reports and focused fixes are welcome. **AI-generated contributions are not accepted**; [CONTRIBUTING.md](CONTRIBUTING.md) explains the rule, and is open about the maintainer's own use of AI. Report security problems [privately](SECURITY.md).

Licensed under [Apache-2.0](LICENSE).
