# Wingseat

Watch the AI agent working on your Mac from any browser, approve what matters, and take the mouse whenever you want.

What it is strict about. The [threat model](docs/THREAT_MODEL.md) lists the tests, and what this does not protect against.

- **It asks from the start.** Commands, edits and MCP calls wait for you. Reading files does not.
- **Only a paired viewer can say yes.** The agent's connection has no message for it.
- **Everything else is a no:** no answer, a lost connection, a crash, an input we cannot parse.
- **No account, no relay, no telemetry.**

This is milestone 3: one Mac, one viewer, and Claude Code or Codex. Read the [threat model](docs/THREAT_MODEL.md) before you rely on it.

## Run it

You need macOS 14 or later, Rust 1.91 or later, and Claude Code 2.1.332 or Codex 0.177.4 or later. The app you start the host from, such as Terminal, needs Screen Recording permission. For `--control` it also needs Accessibility.

`wingseat doctor` checks permissions, agents and hooks, and gives the exact fix for each problem.

1. Build:

   ```sh
   ./scripts/build.sh
   ```

2. Start the host. It prints a link that works once.

   ```sh
   target/release/wingseat host             # view-only, this Mac only
   target/release/wingseat host --control   # the viewer may take the mouse and keyboard
   ```

3. Open the link in a browser. For a phone, listen on this Mac's Tailscale address instead:

   ```sh
   target/release/wingseat host --listen 100.x.y.z:7878
   ```

4. In a different terminal app, start the agent through Wingseat. Arguments go to the agent.

   ```sh
   target/release/wingseat claude -p "clean up the build directory"
   target/release/wingseat codex "clean up the build directory"
   ```

   For Codex, [only some arguments](docs/DESIGN.md#codex-the-same-hook-fewer-guarantees) are passed on. `resume` and `--cd` are not.

Claude Code can read files freely. Codex reads with shell commands, so it asks for those too. Everything else waits for you, whatever permission mode the agent runs in. If you deny, do not answer within two minutes, or lose the connection, the action does not run.

Two things work differently from starting the agent yourself, because [what you approve must be what runs](docs/THREAT_MODEL.md#what-is-approved-is-what-runs):

- Claude Code keeps your `CLAUDE.md` but not your settings, skills, plugins or MCP servers. Add MCP servers with `--mcp-config`.
- Codex has no web search, image generation or memories, and approved commands start with an empty standard input.

While it runs:

- **Allow once** works after you have scrolled through the whole request, and takes two taps.
- **Take control**, or **Pause agent** without `--control`, holds every tool call until you hand back.
- **Stop** pauses the agent with the first tap. A second one, 0.4 to 5 seconds later, kills the agent and the command it is running, then ends the host. If you suspended the agent with Ctrl-Z, it ends when you bring it back with `fg`.
- **Ctrl-\** in the host's terminal forgets every paired device at once, for example when you lost your phone. The host has to be in the foreground there. The next link lets you back in.
- **Session** lists what the agent asked for, and the paired devices, which you can forget. The same list is in `~/.wingseat/actions.jsonl`. Of a shell command it keeps only a plain program name and a hash.

On a phone with control, the picture works like a trackpad: slide to move the pointer, tap to click, tap and slide to drag, two fingers to scroll, a two-finger tap to right-click, pinch to zoom. **Touch** switches to tapping things directly. **Type** opens the keyboard. **⌘** waits for the next key and offers copy and paste. [More](docs/DESIGN.md#phone).

If the connection drops, the page comes back by itself. Requests that were waiting stay denied. A reload works too if the page is on another device over Tailscale. A phone may reload a page that was long in the background. Do not open that address on the Mac through a proxy on another device: [the agent could read the stored secret](docs/THREAT_MODEL.md#coming-back-without-a-new-link). In a browser on the Mac itself, a reload needs the new link that the host prints. On a LAN address, or if the `tailscale` command is missing, every interruption does. [Why](docs/THREAT_MODEL.md#coming-back-without-a-new-link).

## Test it

```sh
cargo test                       # the gate, the network checks and the real hook binary
node --test web/*.test.js
npm --prefix bench install
node bench/agents.mjs            # real Claude Code and Codex: allow, deny, stop, host killed, tricks
node bench/phone.mjs             # touch, typing, layout, two-tap approval, reconnecting, in a pretend iPhone
node bench/ios.mjs               # the same and more in Safari in the iOS Simulator, with real touches and keyboards
node bench/reload.mjs            # what a reload does; --view on another device
node bench/mutants.mjs           # breaks the gate and the viewer checks in 45 ways; a test must notice each
node bench/approval.mjs          # how fast a request arrives and a pause takes hold
node bench/latency.mjs           # latency with a test pattern; --screen for the real display
node bench/input.mjs             # moves the real cursor, only when the Mac has been idle
```

No test needs a permission except `latency.mjs --screen`, `input.mjs` and `ios.mjs`. `ios.mjs` also needs Xcode with an iOS runtime.

## Find your way around

| File | What it owns |
|---|---|
| `src/gate.rs` | Every approval decision. No I/O. Start here |
| `src/viewer.rs`, `src/auth.rs`, `src/tailscale.rs` | The human's channel: page, WebSocket, pairing, devices |
| `src/agent.rs`, `src/hook.rs` | The agent's channel: socket and hook |
| `src/launch.rs`, `src/claude.rs`, `src/codex.rs`, `src/process.rs` | Starting an agent with the gate in place, and ending it |
| `src/card.rs`, `src/log.rs` | What an approval shows, and what is kept of it |
| `src/doctor.rs` | `wingseat doctor` |
| `src/media/` | Capture, H.264 encoding, WebRTC |
| `src/input.rs`, `src/keys.rs` | Mouse and keyboard |
| `web/` | The viewer page. No build step. `cards.js` is the approval, `connection.js` the way back, `touch.js` the fingers, `typing.js` the on-screen keyboard, `view.js` which part of the Mac you see |

[Design](docs/DESIGN.md) explains the choices and [Measurements](docs/MEASUREMENTS.md) has the numbers.

## Contributing

Bug reports and focused fixes are welcome. **AI-generated contributions are not accepted**; [CONTRIBUTING.md](CONTRIBUTING.md) explains the rule, and is open about the maintainer's own use of AI. Report security problems [privately](SECURITY.md).

[Strategy](docs/STRATEGY.md) says what this is and is not. [Scorecard](docs/SCORECARD.md) lists what we want to be best at and what is still unproven.

Licensed under [Apache-2.0](LICENSE).
