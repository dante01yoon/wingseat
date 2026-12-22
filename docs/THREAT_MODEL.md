# Threat model

Wingseat should make sure that a risky tool call from the agent runs only if a human at a paired browser allowed that call. This page lists what enforces that, and where it stops.

## Who is who

- **The human** holds the browser that redeemed the pairing link.
- **The agent** is Claude Code, started with `wingseat claude`. Treat it as hostile, because text on a web page can take it over.
- **Other websites and devices** can send requests to the host.

## What the host promises

| Promise | How | Test |
|---|---|---|
| Deny blocks | The hook exits with code 2, which blocks the call | `allow_lets_exactly_one_action_through`, `bench/claude.mjs` deny |
| No answer blocks | The gate denies after 120 s. A late Allow changes nothing | `timeout_blocks`, `silence_is_a_denial_and_a_late_allow_changes_nothing` |
| No viewer blocks | With nobody paired, the gate denies every call | `nobody_watching_blocks` |
| A lost viewer blocks | The host denies when the socket closes, or after 10 s without a ping | `viewer_disconnect_blocks`, `silent_viewer_counts_as_disconnected` |
| A crashed host blocks | The hook treats a closed connection as a denial. `onFailure: "block"` covers a hook that crashes or hangs | `host_crash_blocks`, `bench/claude.mjs` host-killed |
| Malformed messages block | A bad viewer message disconnects the viewer. A bad agent message or host reply is a denial | the three `malformed_*` tests |
| The agent cannot approve over our channels | The agent's Unix socket has no message for it, and no endpoint returns the credential | `the_agent_cannot_obtain_the_credential_or_approve` |
| Other sites cannot connect | The host checks `Host` on every request and `Origin` on the WebSocket | `foreign_origins_and_hosts_are_refused` |
| Input is off by default | It needs `--control` at the Mac and the turn in the browser | `input_needs_the_grant_at_the_mac_and_the_turn_in_the_browser` |

The credential is a 256-bit random token that works once, compared in constant time. The host keeps it in memory and prints it to its terminal. After pairing, the open WebSocket is the only proof of identity. There is no cookie, because browsers send a localhost cookie to every port, including a server the agent started.

The host listens on `127.0.0.1` unless you name another address. It refuses wildcards and public addresses.

## What it does not protect against

The agent runs as the same macOS user as the host. That user can do a lot, so **everything below needs you to deny the first step, or a separate user account, which M0 does not set up.**

- **An allowed command is not sandboxed.** Once you allow a shell command, it can do anything you can: kill the host and put a fake one on its socket, change files that a later command runs, or leave a process behind. Read what you allow.
- **A permitted terminal passes its permissions on.** macOS gives Screen Recording and Accessibility to an app and to everything started from it. If the agent's terminal app has them, an allowed command can photograph an unused pairing link, or click Allow in a browser on this Mac. Run the agent from a terminal app without those permissions, and approve from another device.
- **The pairing link is readable until you use it.** Anything that can read the host's terminal, such as `tmux capture-pane`, can pair first. Open the link before you start the agent. If a link does not work for you, assume that something else used it and stop the host. Do not send the host's output to a file.
- **Only Claude Code's tools are gated.** Its hooks do not cover other hooks, MCP servers starting up, or commands that you type with `!`. Agents started without `wingseat claude` are not gated at all.
- **Reading is not gated.** `Read`, `Glob` and `Grep` run without asking, subject to Claude Code's own rules.
- **Pause holds the next tool call.** A command that is already running continues. Stop kills it, unless it detached itself from the agent's process tree.
- **Input at the Mac itself does not pause the agent.** Only the viewer can.
- **A LAN connection is not encrypted.** The page, the token and your approvals travel over plain HTTP, so someone on the network can read or change them. The video is encrypted, but its keys are agreed over that same connection. Use Tailscale, which encrypts everything, or stay on localhost. Do not use `tailscale funnel` or another public tunnel.
- **An administrator's managed settings** can turn off Claude Code hooks. Wingseat does not detect that.
