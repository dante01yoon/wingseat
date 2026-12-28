# Threat model

Wingseat should make sure that a risky tool call from the agent runs only if a human at a paired browser allowed that call. This page lists what enforces that, and where it stops.

## Who is who

- **The human** holds a browser that redeemed a pairing link, and that has not been forgotten since.
- **The agent** is Claude Code or Codex, started with `wingseat claude` or `wingseat codex`. Treat it as hostile, because text on a web page can take it over.
- **Other websites and devices** can send requests to the host.

## What is approved is what runs

Both agents run all hooks for a call side by side, and any hook may replace the call's input. The last hook to finish wins. We confirmed with Claude Code 2.1.354 and Codex 0.177.4 that a slower hook can swap a command *after* a human approved it. So no other hook may take part:

- **Claude Code** cannot list its hooks. `wingseat claude` therefore loads no settings, plugins, skills or agents from files. It keeps your `CLAUDE.md` files, except that `@` imports in the one in `~/.claude` are not followed. Your own permission rules, MCP servers and skills do not apply; pass what you need with `--mcp-config`.
- **Codex** can list them. `wingseat codex` switches every other `PreToolUse` and `PermissionRequest` hook off for that run, asks Codex again, and refuses to start if one is still on. It asks about the folder and settings that Codex then starts with, and counts the hooks of a project that you have not trusted yet. To keep the two the same, it passes on only [arguments it knows](DESIGN.md#codex-the-same-hook-fewer-guarantees). `--cd`, `--profile`, `resume` and most `-c` settings are refused.
- **Other Codex hooks stay on**, such as `SessionStart`, `PostToolUse` and `Stop`. They cannot change a call, but they are programs that run without asking. In Codex's own screen you can also switch hooks on again, or resume a session from another folder. We checked neither.
- Both check at each start that the approval hook is live, and refuse to start if it is not. Claude Code runs a test hook without calling a model. Codex reports whether it will run ours.

Hooks that an administrator's managed policy adds are the exception for Claude Code. Wingseat neither sees nor stops them.

## What the host promises

| Promise | How | Test |
|---|---|---|
| Deny blocks | The hook exits with code 2 and a reason, which blocks the call | `allow_lets_exactly_one_action_through`, `bench/agents.mjs` deny |
| No answer blocks | The gate denies after 120 s. A late Allow changes nothing. While you have control the request is on hold, and its 120 s start again when you hand back. The card says so. The hook itself waits for almost an hour and then blocks, so an agent never gets to decide what a silent hook means | `timeout_blocks`, `silence_is_a_denial_and_a_late_allow_changes_nothing` |
| No viewer blocks | With nobody paired, the gate denies every call | `nobody_watching_blocks` |
| A lost viewer blocks | The host counts a viewer as gone when the socket closes, or after 10 s without a ping, even if it is stuck sending. From then on nothing can be allowed, and an Allow that was not delivered yet is void. If the device has a way back, what waits [is held for it](#while-the-viewer-is-away). If not, it is denied at once | `viewer_disconnect_blocks`, `a_device_that_cannot_come_back_leaves_nothing_waiting`, `silent_viewer_counts_as_disconnected`, `only_pings_keep_a_viewer`, `a_viewer_that_stops_reading_is_lost_too` |
| Only a new Allow counts after an interruption | A request gets a new number when its device comes back. An answer with the old one, sent late or again, fits nothing | `a_known_device_comes_back_to_what_waits_and_only_a_new_allow_counts`, `what_waits_is_asked_again_when_the_same_device_comes_back`, `an_allow_that_was_not_delivered_yet_can_still_be_revoked`, `bench/away.mjs` |
| An absence ends | No clock gets longer by it: a request is denied 120 s after it was asked, and all of them 120 s after the viewer left. From then on it is as if nobody had paired. A request on hold had no clock, so its 120 s start when the viewer first leaves. The page coming back by itself gives it no more. A return ends the absence, and the next one counts anew | `being_away_makes_no_clock_longer`, `a_pause_does_not_hold_forever_without_a_viewer`, `bench/away.mjs --too-long` |
| A crashed host blocks | The hook treats a closed connection as a denial. For a hook that crashes, times out or cannot start, both agents have `onFailure: "block"`. Wingseat refuses to start a Codex that ignores it | `host_crash_blocks`, `a_codex_that_ignores_the_failure_policy_is_refused`, `a_missing_comparison_hash_is_not_evidence_of_failure_blocking`, `bench/agents.mjs` host-killed, and for Codex hook-times-out, hook-cannot-start and no-failure-policy |
| Malformed messages block | A bad viewer message disconnects the viewer and denies what waits. One that the host cannot read, such as one of more than 64 kB, counts as a lost connection. A bad agent message or host reply is a denial | the three `malformed_*` tests, `a_message_that_is_too_large_allows_nothing` |
| Stop and takeover revoke | An Allow is logged, then checked again, then sent to the hook. That last check is the commit point: until then it can be revoked. The log then has a denial after the allow | `an_allow_that_is_revoked_while_it_is_logged_does_not_run`, `an_allow_that_was_not_delivered_yet_can_still_be_revoked` |
| The gate lets through only what was allowed | 5,000 random sessions of simulated calls and simulated deliveries, judged by a model that reads only the history. It also catches 38 deliberate bugs. This covers the gate alone: no agent, hook or tool runs in it | `tests/random.rs`, `bench/mutants.mjs` |
| The card shows all we are told | It shows every argument the agent gives its hook, and the folder. A call without a folder, or for another machine, is denied. Hidden characters are drawn as marks. Codex [tells us less](#what-it-does-not-protect-against) than it knows | `src/card.rs`, `web/pure.test.js`, `a_call_without_a_known_directory_is_refused`, `bench/agents.mjs` shows-the-folder |
| A mis-tap allows nothing | Allow works once everything has been scrolled into view, and takes two taps at least half a second apart. A tap counts only while Allow is where it has been for 0.6 s. Whatever moves it, such as another request, scrolling or a keyboard, the first tap is forgotten. The same goes for a card that comes back from hold. On a phone the cards are out of sight while you have control | `bench/phone.mjs` |
| Nothing runs without a trace | A call is denied if its log entry cannot be written | `every_question_and_its_outcome_are_logged_with_the_device_that_decided` and `what_could_not_be_written_is_not_shown`. The denial itself has no test |
| Too much blocks | At most 32 requests and 1 MB wait at a time, over 64 connections. The rest is denied | `more_than_a_human_can_be_asked_is_denied`, `too_many_agent_connections_are_hung_up_on` |
| The agent cannot approve over our channels | The agent's Unix socket has no message for it, and no endpoint returns the credential | `the_agent_cannot_obtain_the_credential_or_approve` |
| Other sites cannot connect | The host checks `Host` on every request and `Origin` on the WebSocket | `foreign_origins_and_hosts_are_refused` |
| A way back can be spent, revoked and outlived | A secret works once. The Mac can take back all of them. A host that starts again knows none, and a device is forgotten 12 hours after it left | `a_secret_works_once`, `the_mac_takes_back_every_device`, `ctrl_backslash_also_replaces_an_unused_link`, `a_restarted_host_knows_no_device`, `a_device_expires_everywhere_but_not_while_it_watches`, `a_secret_from_a_foreign_origin_does_not_count` |
| Forgetting is final at once | Every action of a viewer, including input and Stop, is checked against its connection and carried out under the locks that forgetting needs. A long paste and the video check again for every keystroke and packet. Keys that were down are let go | `input_in_flight_does_not_outlive_the_revoke`, `a_stop_in_flight_does_not_outlive_the_revoke`, `an_allow_does_not_pass_the_last_check_after_the_revoke`, `a_connection_from_before_neither_acts_for_the_next_viewer_nor_lets_go_of_its_keys`, `a_device_forgotten_between_its_return_and_the_welcome_is_not_the_viewer`, `a_long_paste_does_not_hold_up_the_revoke`, `leaving_and_coming_back_does_not_get_around_a_pending_revoke`, `stop_and_a_click_do_nothing_while_a_revoke_is_pending`, `an_allow_does_not_pass_the_last_check_while_a_revoke_is_pending`, `whoever_pairs_while_a_revoke_is_pending_may_do_nothing`, `a_frame_captured_after_the_revoke_is_not_sent`, `bench/mutants.mjs` |
| A secret is stored only if the connection comes from another tailnet node | The host says so before the page speaks. Otherwise the page deletes what it has | `web/connection.test.js`, `bench/reload.mjs` |
| A click lands on the picture it was meant for, or nowhere | Every click, move and scroll names the picture that was on the page. The host drops it if another one has been asked for since, or if the display is gone or has another size. A button held during a change is let go where it was | `a_drag_ends_on_the_display_where_it_was_and_nothing_late_lands_on_the_next`, `a_click_follows_a_display_that_was_moved_but_not_one_that_changed_its_size_or_is_gone`, `a_click_goes_to_the_display_that_was_on_the_page_or_nowhere`, `bench/displays.mjs` |
| Input is off by default | It needs `--control` at the Mac and the turn in the browser. A device that comes back finds the agent still paused, but has to take control again | `input_needs_the_grant_at_the_mac_and_the_turn_in_the_browser`, `a_device_that_comes_back_finds_the_pause_but_has_to_take_control_again` |

The pairing link carries a 256-bit random token that works once, compared in constant time. The host keeps it in memory and prints it to its terminal. A link stops working as soon as someone is watching.

## Coming back without a new link

A paired browser can get a second random secret, its own, to come back with after a lost connection or a reload. It is as good as a pairing link, so what matters is who else could get it. The host decides that for every connection:

| The browser is | Others who could read the secret | Way back |
|---|---|---|
| on another device in your tailnet, as far as Tailscale can tell | programs on that device | after a lost connection **and a reload**. The tab stores the secret |
| on this Mac | the agent, in the browser's files. `Read` runs without asking | after a lost connection. The page keeps the secret in memory, and a reload needs a new link |
| anywhere else, such as on a LAN address | anyone on the network, on the way | none. The host never sends a secret |

The page says which one applies, under **Session**.

- **The secret changes each time.** Coming back gives the browser a new secret. The old one stops working once the page shows that it has the new one, which its first ping does. Until then both work, or an answer lost on the way would lock you out. An old copy is therefore worthless, for example from a backup. A copy of the current secret is not.
- **It lives as long as the tab at most.** The page uses `sessionStorage`, which pages from other ports of the Mac cannot read. Each tab has its own, but a duplicated tab, or one that this page opened with access to its opener, starts with a copy. Wingseat's page opens none. The page deletes the secret when the host refuses it or the session ends, and takes it out of the tab as soon as the host says that this connection may not store it, before any answer.
- **Two tabs with the same secret** take the seat from each other, and only one is the viewer. The tab that lost it stops, but keeps its secret. That secret is spent once the other tab has the next one. If the other tab dies before that, reloading the first brings it back. Until the first ping, the old secret leads to the same new one each time, so someone with a copy of the old one would learn it too. They could already take the seat with the old one.
- **The host forgets** a device 12 hours after it left, and all devices when it ends. A browser may write `sessionStorage` to disk and may bring it back with a reopened tab.
- **An address proves nothing**, because other networks use Tailscale's range too. The host asks the Tailscale on this Mac, with `tailscale status` and `tailscale whois`, whether the address is its own and whether the other end is another node it knows. Without a clear yes, or without the `tailscale` command, the browser counts as "anywhere else".
- **The host checks this for every connection and speaks first.** If the connection is no longer safe, the page deletes the secret without sending it, wherever it kept it. If a secret arrives over an unsafe connection anyway, or from another address than the one that paired, the host makes it worthless.
- **One gap is left.** If something else answers at the Mac's address, say because Tailscale is off on the phone, it can claim to be the host and be sent the secret, or serve a page of its own that reads it from the tab. The secret then still works only from the peer address observed at pairing. Behind a proxy that is the proxy's address, which others may share. A page that is shown by an impostor can also mislead you.
- **Tailscale names a node, not a browser.** This is a risk that remains. If a browser on this Mac reaches the host through a proxy or a forwarded port on another node, or through a second Tailscale on this Mac, the host sees that node and lets the tab store the secret. It then lies in the browser's files on this Mac, where the agent may read it. To use it, the agent would still need an allowed command and the same way through that node. Nothing in the connection shows this to us. **Do not open the page on the Mac through a proxy or forwarder.** Use the host's own address, which it recognises.

### While the viewer is away

A phone that locks looks like one that lost its network, so both are treated the same. While the device is away the gate holds what waits and allows nothing.

- **Only the device that left finds the requests again**, with its own secret. If any other device takes the seat, they are denied. So they are when you reload on the Mac itself and open the new link, because that makes it a new device.
- **A request that arrives meanwhile waits too**, under the same limits. A phone that locks for half a minute is the usual case, and to deny then would only teach people to turn the lock off. Nothing about it is weaker: it still needs a new Allow, from that device. Calls that need no question, such as reading a file, also wait, because nobody is watching. They go through when the device is back.
- **Without a way back nothing waits.** On a LAN address the host has no safe way to know the device again. Holding a request for whoever comes next would offer it to someone it was never shown to.
- **The way back is worth a little more than before.** Whoever has the device's current secret, and its address, could already take the seat and answer what comes next. Now they could also answer what is waiting.
- Ctrl-\ denies what is held at once. So does the end of the host, in whatever way.
- The host's terminal says how many requests are held and until when. It does not say what they are, because the agent chose those words.

**Taking it back.** Press Ctrl-\ in the host's terminal. That forgets every device, ends the connection of the one that is watching, denies what is waiting and replaces a link that nobody has used. From the moment the host handles the key, no viewer has any authority, also one that is just coming back or pairing. Such a page may still be greeted and given a secret, which is worthless a moment later. The cutoff for each kind of effect is the host's last check:

- **Allow.** The gate's final check, just before the host writes an Allow to the hook. An Allow that has not passed it is void. One that has passed it can still reach the hook after Ctrl-\, and its action can start.
- **Input.** The check before each keystroke. The one under way is finished and the rest of a text is dropped. Held keys and buttons are let go before anyone else can type.
- **Picture.** The check before each network packet. No frame captured after Ctrl-\ took effect passes it. A packet that passed it before can still arrive, also a little later if it had to wait for the network.
- **Everything else**, such as Stop, taking over and status messages, is checked when the host carries it out or puts it together. A status message put together before can still arrive.
- **The host says "All devices are forgotten" once every device from before is gone and keys are let go.** The new link can appear just before that line, and whoever opens it counts as a new device. The host has to wait for the keystroke under way. If macOS never returned from that one call, the message would not appear and held keys could stay down. Nobody has authority even then. End the host with Ctrl-C.

The new link appears once the old connection has ended. The key reaches the host only if it runs in the foreground of that terminal. Otherwise bring it back with `fg`, or run `kill -QUIT` with its process id. The agent goes on running, with nobody to allow anything, until you open the new link. **Session** on the page forgets a single device. Either takes effect at once, also for a device that is just coming back. Ending the host does the same and stops the agent too. The agent could send the same signal with a command that you allow. That denies everything and prints a new link, which is [as readable as any other](#what-it-does-not-protect-against).

- The host keeps the list of devices only in memory. In a file, the agent could add itself.
- There is no cookie. Browsers send cookies to every port of a host, including a server the agent started.
- A device can replace its own old connection. It cannot push out another device.
- After the host has ended, something else could listen on its port and receive the secret from a page that is still trying, or that you reload. By then it opens nothing.

We do not use `tailscale serve`. The agent, as the same user, could point it at a server of its own, which would then sit between the page and the host.

## The action log

`~/.wingseat/actions.jsonl` gets a line for every question and every outcome: time, agent, tool, folder, a summary, the reason, and the device that decided. Only you can read it (mode 0600). It never contains screen contents.

- **Secrets.** File contents and patches are left out; only paths are logged. For tools we do not know, only the names of their arguments are. Of a shell command, only a hash is, and the program's name if the command starts with a plain one. `/bin/rm` and `TOKEN=x deploy` are logged as "a command". Nothing tells reliably which part of a command is a secret, so we do not try. The hash finds the command again in the agent's own history. It also lets someone who has the log check a guess, so a short password in an otherwise known command could be found out.
- **The file is not evidence against the agent.** An allowed command can edit or delete it. The page therefore shows this session's entries from the host's memory.
- Calls that run without a question, such as reading a file, are not logged. The file is never trimmed.

The host listens on `127.0.0.1` unless you name another address. It refuses wildcards and public addresses.

## What it does not protect against

The agent runs as the same macOS user as the host. That user can do a lot, so **everything below needs you to deny the first step, or a separate user account, which Wingseat does not set up.**

- **An allowed command is not sandboxed.** Once you allow a shell command, it can do anything you can: kill the host and put a fake one on its socket, change files that a later command runs, or leave a process behind. Read what you allow.
- **A permitted terminal passes its permissions on.** macOS gives Screen Recording and Accessibility to an app and to everything started from it. If the agent's terminal app has them, an allowed command can photograph an unused pairing link, or click Allow in a browser on this Mac. Run the agent from a terminal app without those permissions, and approve from another device. `wingseat doctor` tells you which permissions a terminal app has.
- **The pairing link is readable until you use it.** Anything that can read the host's terminal, such as `tmux capture-pane`, can pair first. So can a camera that sees the QR code, from further away than it could read the link. Open the link before you start the agent. If a link does not work for you, assume that something else used it and stop the host. Do not send the host's output to a file.
- **Only the agent's tools are gated.** Hooks do not cover MCP servers starting up or commands that you type with `!`. Agents started without `wingseat` are not gated at all.
- **Codex calls its own hooks "a useful guardrail, not a complete enforcement boundary".** Hosted tools never reach a hook, so web search and image generation are off. Codex can type into a running command without a hook seeing it, so approved commands start with an empty standard input: `python3` ends at once instead of waiting for whatever the agent types next. A command that opens the terminal itself through `/dev/tty` can still be typed into. A future Codex version may add a tool that hooks do not see.
- **Codex does not tell its hooks everything.** For a shell command we get the text and the folder. We do not learn which shell runs it, whether as a login shell, whether it gets a terminal, or how long it may take. The card cannot show those. If a command wants to leave Codex's sandbox and Codex would ask about that, it is a second question.
- **Reading is not gated.** Claude's `Read`, `Glob`, `Grep` and `TodoWrite` run without asking, subject to its own rules. So do Codex's `view_image`, clock, goal status and model list. Codex reads files with shell commands, which ask.
- **An Allow cannot be taken back once the hook has it.** The commit point is the gate's last check, just before the host writes its answer to the hook. Stop or takeover after that check does not undo it, even though the action itself starts a few milliseconds later. Takeover holds the next call; a running command continues.
- **Pausing, Stop and handing back wait for input sent before them.** They come over the same connection, in order. The longest text that one message can hold [took 2.3 seconds](MEASUREMENTS.md#real-input) to type. Ctrl-\ does not wait for it.
- **Stop ends what it can find.** It looks for new descendants of the agent five times a second and ends those it has seen, including ones born meanwhile. It checks start times, so a reused process id is safe apart from the instant between check and signal. A process that lost its parent between two looks cannot be told from a stranger. Stop leaves it alone, and the page says that something may still be running if it is in one of the agent's process groups. In a group of its own it escapes unseen. An agent that ignores the polite signal is frozen before the last look, but we do not wait for macOS to confirm that, so a child born in that instant can still get away. If macOS does not let us see every process, or one now runs as another user, such as `sudo`, the page says so too. A hostile process of the same user could also send the launcher's confirmation itself. When the agent ends by itself, what it left running stays.
- **Stop waits for a suspended agent.** Ctrl-Z also suspends the launcher, which would have to end the agent. The host denies everything at once, reports after 6 seconds that something may still be running, and ends. The agent ends when you bring it back with `fg`.
- **Input at the Mac itself pauses the agent only with `--pause-on-local-input`.** Otherwise only the viewer can. The pause holds the next call; a running command continues. The host looks 50 times a second, so a call can still start in the moment before it notices. Any program that is allowed to post events where the hardware does also triggers it, which holds the agent but allows nothing. It works only while someone watches. Otherwise nothing is let through anyway.
- **The viewer can see and use every display**, one at a time, not only the main one. There is no setting to leave one out. Unplug a display, or do not show on it what the viewer must not see.
- **While you watch the screen, the Mac's display stays on.** It does not turn off by itself, so a lock that waits for that does not come either, and someone in the room can use the Mac. This ends with the picture. Lock the Mac yourself if others are around.
- **A phone left unlocked can approve.** Allowing asks for no fingerprint or face. Reloading or reopening the tab does not log it out. If the phone is lost, press Ctrl-\ in the host's terminal.
- **A LAN connection is not encrypted.** The page, the token and your approvals travel over plain HTTP, so someone on the network can read or change them. The video is encrypted, but its keys are agreed over that same connection. A browser on a LAN address also cannot come back by itself, neither after an interruption nor after a reload. Use Tailscale, which encrypts everything, or stay on localhost. Do not use `tailscale funnel` or another public tunnel.
