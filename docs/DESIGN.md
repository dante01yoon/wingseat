# Design

Why milestone 0 has the shape it has. Two independent designs and a spike came first. This is what survived.

## Three processes, two channels

```
 browser ── HTTP + WebSocket, WebRTC video ── wingseat host ── Unix socket ──┬─ wingseat claude/codex ── agent
 (human)          TCP, paired                 gate, screen, input            └─ wingseat hook  (once per tool call)
```

What a message can do depends on the channel it arrives on. The viewer's channel can decide. The agent's channel can ask, wait and be told to stop. They share no listener and no message type.

The host does not start the agent. macOS would then give the agent the host's Screen Recording and Accessibility permissions, and the agent could click Allow itself. `wingseat claude` or `wingseat codex` runs in your terminal, keeps a connection to the host, and kills the agent when the host says stop or disappears.

## A gate that fails closed by ownership

`Gate` in `src/gate.rs` is a state machine without I/O. A waiting call is an entry that owns the only sender for its answer. Remove the entry for any reason, and the hook sees a closed channel, which it treats as a denial. Only one line in the program can send Allow, and only one can deliver it.

`Turn` is `Agent` or `Human`. Pausing and controlling are the same value, so no state exists in which the human is clicking while the agent acts.

## Why a PreToolUse command hook

| Mechanism | Verdict |
|---|---|
| `PreToolUse` hook, `command` type | **Chosen.** Runs before every tool call, in every permission mode, including `--dangerously-skip-permissions` |
| `PermissionRequest` hook | Runs only when Claude Code would have asked. It never runs in bypass mode, and an allow rule in the project's settings skips it |
| `--permission-prompt-tool` | Same gap as above |
| An MCP tool the agent should call | The agent can use its shell instead |
| `PreToolUse` hook, `http` type | One process fewer. But it depends on `onFailure` alone, which older versions ignore, and it puts an agent endpoint on the viewer's listener |

Claude Code lets a call through when a hook crashes or times out. Two things prevent that. The hook exits with code 2 on every error it can see, and `onFailure: "block"` covers the ones it cannot. The same hook is on `PreSkillShellCommand`, because shell commands embedded in skills do not reach `PreToolUse`.

Any other hook may replace a call's input after we approved it, so Claude Code starts with `--setting-sources ""`. We looked for something milder. Returning the approved input ourselves works only if our hook finishes last. Answering `ask` does not raise a second, final question in `-p` mode. The managed-only lock also drops our hook. Scanning files for hooks would miss some places and any file added later. `--add-dir` brings `CLAUDE.md` back.

The settings go in through `--settings` for that one run, so your own Claude Code settings do not change. The launcher refuses flags such as `--bare` that would remove the hook.

## Codex: the same hook, fewer guarantees

We compared Codex's interfaces on 0.177.4, by documentation and by running them.

| Mechanism | Verdict |
|---|---|
| `PreToolUse` hook | **Chosen.** Sees shell commands, `apply_patch`, MCP tools, calls made from code mode and calls by subagents, in every approval mode |
| `PermissionRequest` hook | **Also used**, but it covers only calls that want to leave Codex's sandbox. The card says so |
| App-server approvals | No answer means no action, which is what we want. But Codex asks only for what its own policy does not already allow, and the policy that asked for everything is gone. We would also have to replace the whole terminal UI |
| Sandbox alone | Blocks without asking |

What a Codex hook does not give us, and what we do about it:

| We ran | Codex did | So |
|---|---|---|
| A hook that exits 1, aborts or times out | ran the command | A shell around the hook turns any failure into a block. The hook gives up a minute before Codex would |
| A hook that exits 2 and prints nothing | ran the command | The shell always prints a reason |
| `write_stdin` into an approved `python3` | no hook saw it | Approval rewrites the command to start with `exec </dev/null` |
| A hook that nobody reviewed | skipped it with a warning | We state the hash of our own hook for this run. We do not use `--dangerously-bypass-hook-trust`, which would also trust a project's hooks |

The hash comes from `hooks/list`, and a second `hooks/list` proves that it took. That costs about a second per start.

## Media

- **str0m** does the WebRTC. It does no I/O of its own, so one task owns the connection, the socket and the frame queue without locks. It fitted the first time, so we did not try webrtc-rs.
- **The `objc2` bindings** reach ScreenCaptureKit and VideoToolbox directly. The `screencapturekit` crate is safer to call, but it adds a Swift build step.
- **H.264 Constrained Baseline** is the profile that every WebRTC browser has to support. HEVC needs a second path for negotiation and parameter sets, and at 3.4 Mbit/s there was nothing to gain, so we left it out.
- **The RTP timestamp is the capture time.** The browser reads it back for every frame and needs no other data to compute latency.
- **Control uses the WebSocket**, not a WebRTC data channel. Approvals then keep working when the video fails, and one check covers one connection. Lost packets can delay a mouse event.

## Rejected

- **Reconnecting with a stored credential.** Whatever the browser stores, a process of the same user might read. In M0 a reload needs a new link. M1 needs a better answer, such as WebAuthn.
- **Guessing which shell commands are safe.** `Bash` always asks. A parser that is wrong once is worse than a question.
- **Freezing the agent with SIGSTOP during a pause.** It would also stop a running command, but it leaves an interactive terminal in an unknown state. Holding the next call was enough for M0.
- **Control granted from the browser alone.** The strategy asks for a separate grant, so it is given at the Mac.

## Known limits

- One viewer, the main display, no audio.
- On a phone you can tap, but not drag, scroll or type. Touch browsers raise mouse events only for taps, and their keyboards do not report physical keys.
- The bitrate is a fixed 12 Mbit/s target and does not adapt to a slow network.
- Capture stops if the display configuration makes ScreenCaptureKit end the stream. The viewer is told and has to reload.
- Real mouse and keyboard events have not been confirmed end to end. Unit tests check the events we build, but `bench/input.mjs`, which posts them, waits for an idle Mac and has not had one. Nothing has run on a Retina display either.
