# Threat model

Wingseat should make sure that a risky tool call from the agent runs only if a human at a paired browser allowed that call. This page lists what enforces that, and where it stops.

## Who is who

- **The human** holds the browser that redeemed the pairing link.
- **The agent** is Claude Code or Codex, started with `wingseat claude` or `wingseat codex`. Treat it as hostile, because text on a web page can take it over.
- **Other websites and devices** can send requests to the host.

## What is approved is what runs

Both agents run all hooks for a call side by side, and any hook may replace the call's input. The last hook to finish wins. We confirmed with Claude Code 2.1.354 and Codex 0.177.4 that a slower hook in a project could swap a command *after* a human approved it. So no other hook may take part:

- **Claude Code** cannot list its hooks. `wingseat claude` therefore loads no settings, plugins, skills or agents from files. It keeps `CLAUDE.md`. Your own permission rules, MCP servers and skills do not apply; pass what you need with `--mcp-config`.
- **Codex** can list them. `wingseat codex` switches every other `PreToolUse` and `PermissionRequest` hook off for that run, asks Codex again, and refuses to start if one is still on.
- Both check at each start that the approval hook is live, and refuse to start if it is not. Claude Code runs a test hook without calling a model. Codex reports whether it will run ours.

Hooks that an administrator's managed policy adds are the exception for Claude Code. Wingseat neither sees nor stops them.

## What the host promises

| Promise | How | Test |
|---|---|---|
| Deny blocks | The hook exits with code 2 and a reason, which blocks the call | `allow_lets_exactly_one_action_through`, `bench/agents.mjs` deny |
| No answer blocks | The gate denies after 120 s. A late Allow changes nothing. While you have control the request is on hold, and its 120 s start again when you hand back. The card says so | `timeout_blocks`, `silence_is_a_denial_and_a_late_allow_changes_nothing` |
| No viewer blocks | With nobody paired, the gate denies every call | `nobody_watching_blocks` |
| A lost viewer blocks | The host denies when the socket closes, or after 10 s without a ping, even if it is stuck sending | `viewer_disconnect_blocks`, `silent_viewer_counts_as_disconnected`, `only_pings_keep_a_viewer`, `a_viewer_that_stops_reading_is_lost_too` |
| A crashed host blocks | The hook treats a closed connection as a denial. For a hook that crashes, Claude Code has `onFailure: "block"`. Codex has nothing like it, so the hook runs in a shell that turns every failure into a block | `host_crash_blocks`, `every_way_the_hook_can_fail_is_a_block_with_a_reason`, `bench/agents.mjs` host-killed |
| Malformed messages block | A bad viewer message disconnects the viewer. A bad agent message or host reply is a denial | the three `malformed_*` tests |
| Stop and takeover revoke | An Allow is checked again right before the hook gets it | `an_allow_that_was_not_delivered_yet_can_still_be_revoked` |
| The card is complete | It shows every argument. Hidden characters are drawn as marks | `src/card.rs`, `web/pure.test.js` |
| Too much blocks | At most 32 requests and 1 MB wait at a time, over 64 connections. The rest is denied | `more_than_a_human_can_be_asked_is_denied`, `too_many_agent_connections_are_hung_up_on` |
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
- **Only the agent's tools are gated.** Hooks do not cover MCP servers starting up or commands that you type with `!`. Agents started without `wingseat` are not gated at all.
- **Codex calls its own hooks "a useful guardrail, not a complete enforcement boundary".** Hosted tools never reach a hook, so web search and image generation are off. Codex can type into a running command without a hook seeing it, so approved commands get no input: `python3` ends at once instead of waiting for whatever the agent types next. A future Codex version may add a tool that hooks do not see.
- **Something must be left to run the Codex hook.** If the shell around the hook cannot start or is itself killed, Codex runs the call. An earlier command that you allowed could arrange that.
- **Reading is not gated.** Claude's `Read`, `Glob`, `Grep` and `TodoWrite` run without asking, subject to its own rules. So do Codex's `view_image`, clock, goal status and model list. Codex reads files with shell commands, which ask.
- **An Allow cannot be taken back once the hook has it.** Stop or takeover after that moment, which is a few milliseconds before the action starts, does not undo it. Takeover holds the next call; a running command continues.
- **Stop ends what it can find.** It ends the agent's descendants, including ones born meanwhile, and orphans in their process groups. It checks start times, so a reused process id is safe apart from the instant between check and signal. A process that detached into a new group and lost its parent before Stop escapes. The page says so if a launcher does not confirm that everything it knows of is gone, but a hostile process of the same user could send that confirmation itself.
- **Input at the Mac itself does not pause the agent.** Only the viewer can.
- **A LAN connection is not encrypted.** The page, the token and your approvals travel over plain HTTP, so someone on the network can read or change them. The video is encrypted, but its keys are agreed over that same connection. Use Tailscale, which encrypts everything, or stay on localhost. Do not use `tailscale funnel` or another public tunnel.
