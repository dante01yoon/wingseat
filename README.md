# Wingseat

Watch the AI agent working on your Mac from any browser, approve what matters, and take the mouse whenever you want.

This is milestone 0: a working proof for one Mac, one viewer and Claude Code. Read the [threat model](docs/THREAT_MODEL.md) before you rely on it.

## Run it

You need macOS 14 or later, Rust 1.91 or later, and Claude Code 2.1.332 or later. The app you start the host from, such as Terminal, needs Screen Recording permission. For `--control` it also needs Accessibility.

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

4. In a different terminal app, start Claude Code through Wingseat. Arguments go to `claude`.

   ```sh
   target/release/wingseat claude -p "clean up the build directory"
   ```

Claude Code can read files freely. Everything else waits for you, whatever permission mode it runs in. If you deny, do not answer within two minutes, or lose the connection, the action does not run.

- **Take control**, or **Pause agent** without `--control`, holds every tool call until you hand back.
- **Stop session** kills the agent and the command it is running, then ends the host.

If the viewer disconnects or reloads, the host prints a new link.

## Test it

```sh
cargo test                       # the gate, the network checks and the real hook binary
node --test web/pure.test.js
npm --prefix bench install
node bench/claude.mjs            # real Claude Code: allow, deny, pause, stop, host killed
node bench/latency.mjs           # latency with a test pattern; --screen for the real display
node bench/input.mjs             # moves the real cursor, only when the Mac has been idle
```

No test needs a permission except `latency.mjs --screen` and `input.mjs`.

## Find your way around

| File | What it owns |
|---|---|
| `src/gate.rs` | Every approval decision. No I/O. Start here |
| `src/viewer.rs`, `src/auth.rs` | The human's channel: page, WebSocket, pairing |
| `src/agent.rs`, `src/hook.rs`, `src/launch.rs` | The agent's channel: socket, Claude Code hook, launcher |
| `src/media/` | Capture, H.264 encoding, WebRTC |
| `src/input.rs`, `src/keys.rs` | Mouse and keyboard |
| `web/` | The viewer page. No build step |

[Design](docs/DESIGN.md) explains the choices and [Measurements](docs/MEASUREMENTS.md) has the numbers.

## Contributing

Bug reports and focused fixes are welcome. **AI-generated contributions are not accepted**; [CONTRIBUTING.md](CONTRIBUTING.md) explains the rule, and is open about the maintainer's own use of AI. Report security problems [privately](SECURITY.md).

[Strategy](docs/STRATEGY.md) says what this is and is not. [Scorecard](docs/SCORECARD.md) lists what we want to be best at and what is still unproven.

Licensed under [Apache-2.0](LICENSE).
