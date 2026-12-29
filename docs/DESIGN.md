# Design

Why Wingseat has the shape it has, up to milestone 3. Two independent designs and a spike came before milestone 0. This is what survived.

## Three processes, two channels

```
 browser ── HTTP + WebSocket, WebRTC video ── wingseat host ── Unix socket ──┬─ wingseat claude/codex ── agent
 (human)          TCP, paired                 gate, screen, input            └─ wingseat hook  (once per tool call)
```

What a message can do depends on the channel it arrives on. The viewer's channel can decide. The agent's channel can ask, wait and be told to stop. They share no listener and no message type.

The host does not start the agent. macOS would then give the agent the host's Screen Recording and Accessibility permissions, and the agent could click Allow itself. `wingseat claude` or `wingseat codex` runs in your terminal, keeps a connection to the host, and kills the agent when the host says stop or disappears.

## A gate that fails closed by ownership

`Gate` in `src/gate.rs` is a state machine without I/O. A waiting call is an entry that owns the only sender for its answer. Remove the entry for any reason, and the hook sees a closed channel, which it treats as a denial. Only one line in the program can send Allow, and only one can deliver it.

`Turn` is `Agent` or `Human`. Pausing and controlling are the same value, so no state exists in which the human is clicking while the agent acts. The turn outlives the viewer. If your phone loses its network while you have control, the agent does not get to continue when it comes back. The mouse and keyboard belong to the connection that took them, so you take control again.

When the viewer leaves, the gate goes from `Watched` to `Away`, which has no place for an allowed call. Coming back makes a new `Watched`, and gives each waiting call a new number to answer with. See [Holding what waits](#holding-what-waits).

`tests/random.rs` checks the gate against a second description of the same rules. The gate keeps state. The model keeps only the history and reads it from the start for every call, so the two are unlikely to share a mistake. `bench/mutants.mjs` breaks the gate in 38 ways, one at a time, and the test notices each one. It does the same with 25 ways to break the checks on who may act and see, for the unit tests.

## Why a PreToolUse command hook

| Mechanism | Verdict |
|---|---|
| `PreToolUse` hook, `command` type | **Chosen.** Runs before every tool call, in every permission mode, including `--dangerously-skip-permissions` |
| `PermissionRequest` hook | Runs only when Claude Code would have asked. It never runs in bypass mode, and an allow rule in the project's settings skips it |
| `--permission-prompt-tool` | Same gap as above |
| An MCP tool the agent should call | The agent can use its shell instead |
| `PreToolUse` hook, `http` type | One process fewer. But it depends on `onFailure` alone, which older versions ignore, and it puts an agent endpoint on the viewer's listener |

Claude Code lets a call through when a hook crashes or times out. Two things prevent that. The hook exits with code 2 on every error it can see, and `onFailure: "block"` covers the ones it cannot. The same hook is on `PreSkillShellCommand`, because shell commands embedded in skills do not reach `PreToolUse`.

Any other hook may replace a call's input after we approved it, so Claude Code starts with `--setting-sources ""`. We looked for something milder. Returning the approved input ourselves works only if our hook finishes last. Answering `ask` does not raise a second, final question in `-p` mode. The managed-only lock also drops our hook. Scanning files for hooks would miss some places and any file added later. `--add-dir` brings back the project's `CLAUDE.md`. Yours goes in as text: adding `~/.claude` as a directory would let the agent work in there, and Claude Code asks about it at every start.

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
| A hook that exits 1, aborts, times out, or exits 2 and prints nothing | ran the command | `onFailure = "block"`. Codex does not list that setting, but its hash covers it: we ask twice, with and without, and refuse to start if the hash is the same |
| An allow that does not change the input | took it for a failed hook | To allow a patch or an MCP call, the hook says nothing |
| The background agent that tidies up memories | skipped the hooks of a session | `features.memories=false` for this run |
| `write_stdin` into an approved `python3` | no hook saw it | Approval rewrites the command to start with `exec </dev/null` |
| A hook that nobody reviewed | skipped it with a warning | We state the hash of our own hook for this run. We do not use `--dangerously-bypass-hook-trust`, which would also trust a project's hooks |

The hash comes from `hooks/list`, and another `hooks/list` proves that it took. That costs about a second per start.

The answer holds only for the folder and settings we asked about, so the start has to match. A list of arguments that break this would always miss some. `wingseat codex` therefore passes on only what it knows: `exec`, one prompt, `-m`, `-i`, `-s`, `-a`, `-o`, `--add-dir`, `--color`, `--ephemeral`, `--json`, `--no-alt-screen`, `--output-schema`, `--skip-git-repo-check`, `--dangerously-bypass-approvals-and-sandbox`, and `-c` for `model_reasoning_effort` and `mcp_servers.NAME`. Codex may ask you to trust a folder after our check, so we ask about it as if you already did.

## Whose process is it

Stop must end what the agent started and nothing else. Only descent proves that, and only while the parent is alive, so the launcher keeps looking while the agent runs.

A process group is not proof. The agent shares the terminal's foreground group with whatever else you started there. A session of its own would settle it, but takes the terminal away from the agent. A group of its own would mean handing the terminal back and forth on every Ctrl-Z, as a shell does, and a process could still leave it. So a stray in one of the agent's groups is reported and not signalled.

## Coming back

The [threat model](THREAT_MODEL.md#coming-back-without-a-new-link) has the rules. These are the alternatives.

| Way back | Verdict |
|---|---|
| Random secret per device, in the memory of the host and the page | **Chosen.** Little code, works over plain HTTP inside Tailscale, and nothing on the Mac for the agent to steal or change |
| The same secret in the tab's `sessionStorage` | **Chosen for connections from other tailnet nodes**, so that a reload works. Not on this Mac, where the agent can read the browser's files. A proxy on another node [hides that](THREAT_MODEL.md#coming-back-without-a-new-link) |
| `localStorage` or IndexedDB | Outlives the tab, and every tab at the address can read it. That buys nothing a reload needs |
| A key that JavaScript cannot export (WebCrypto) | Needs HTTPS or localhost, so not the page over Tailscale. On localhost the key would still be in the browser's files |
| WebAuthn (Face ID) | Stronger: the secret never leaves the phone. But it needs HTTPS or localhost, a list of keys the agent must not edit, and a scan after every short interruption. Still a good idea for the approval itself |
| HTTPS through `tailscale serve` | The agent can reconfigure it, and would then sit in the middle |
| A cookie | Goes to every port on the Mac |

`WayBack` in `src/auth.rs` has three values: none, page and tab. The host works it out for each connection and says it first, so the page cannot store or send a secret on its own judgement.

The seat and the gate have a lock each, always taken in that order. The mouse and keyboard are behind the gate's lock. Admitting a viewer and forgetting devices hold both locks, so nothing happens between the two halves of a revocation.

The host numbers its viewers. A connection can do something only through `Host::as_viewer`, which takes both locks, checks the number, and lends out the actions: decide, take over, hand back, input, stop, forget. The gate and the input are private to `src/host.rs`, so a message handler that skips the check does not compile. When the human's turn ends for any reason, all keys and buttons are let go under the same lock, before a next viewer can press one.

Two things cannot wait for the locks. A long paste holds them itself, and the video should not contend for them. So the check itself needs no lock. `Host::is_present` reads two atomics: who the viewer is, and how many revocations are pending. Only Ctrl-\ writes the second. It counts itself in before it waits for the locks, and out once everything is forgotten. Until then nobody is present, whoever leaves, comes back or pairs meanwhile, and whoever takes the gate's lock to change anything drops what was allowed.

`Host::as_viewer` and the status use the same check under the lock, a paste before every keystroke, and the video before every packet. So Ctrl-\ waits for one keystroke at most, a press and its release, plus letting go of what is held.

A replaced tab does not try again by itself. Two live tabs would then take the seat from each other forever. It keeps its secret and asks for a reload, or for a new link where a reload would not work.

A secret is replaced each time it is used, with one step in between. The host keeps the old one until the first ping after the new one was sent, because the page stores the new one before it pings. Without that step, a phone that loses its network at the wrong moment would need a new link. Until that ping, the old secret always leads to the same new one. Tabs that replace each other quickly then all hold a secret that still works, whichever of them is left.

The Mac prints a link only when the seat is free. After Ctrl-\ that is once the old connection has ended, so the link normally works from the moment it is visible. The exception is a known device that comes back between the moment the link is made and the moment it is printed. It takes the seat, and the link on the screen is already void. The next one is printed when that device leaves.

Ctrl-\ is the signal for taking back all devices because it needs no reading from the terminal, which would suspend a host in the background, and no command on the agent's socket.

The page notices a dead connection when nothing arrives for 4 seconds and tries again every second. If its own timers stood still, the phone was asleep. It then listens again before giving up. The host gives up after 10 seconds.

## Holding what waits

A phone locks after half a minute, and the host used to deny everything 10 seconds later. Now what waits is held for the device that left. The [threat model](THREAT_MODEL.md#while-the-viewer-is-away) has the rules. These are the choices.

- **One number, and no clock is ever extended.** A request has two minutes from when it was asked, there or not, so the time on the card stays true. One that is on hold gets its two minutes when you first leave, and more only if you press a button. The absence has two minutes as well. The later a request comes in an absence, the less time it has. The alternative, two minutes for each request however long the phone has been away, would make an agent that nobody watches wait two minutes for each no.
- **What arrives meanwhile waits too.** To hold only what was there before would miss the usual case: the phone locks first, and then the agent asks.
- **A new number for each return**, instead of a rule that the page must not repeat an answer. The host does not have to trust the page's memory. The page also forgets the first tap on Allow.
- **A device that comes back does not get the mouse back.** You may unlock the phone by picking it up. The agent stays paused, and **Take control** is next to **Hand back**.
- **A message our page would never send ends the hold.** That is not a lost network.

## Someone at the Mac

With `--pause-on-local-input`, moving the Mac's own pointer, clicking, scrolling or typing pauses the agent, as **Pause agent** does. The page says that someone used the Mac. **Hand back** in the viewer lets the agent go on. There is no other way, and it does not go on by itself: we cannot know whether the person is done.

- **It is off unless you ask for it.** Whoever started the agent may still be working at that Mac, and would pause it with every keystroke.
- **We count, we do not listen.** macOS counts the events of each kind that the hardware sent, and tells any program without a permission. We look 50 times a second whether a count has changed. An event tap would be told at once, but needs a permission and sees every key. A gesture that is none of these, such as a swipe between desktops, does not count by itself.
- **Our own input must not count.** Events that we post where the hardware's come in (`HIDEventTap`) do change those counts, so with this option we post them one step later (`SessionEventTap`), where they do not. Without the option nothing about the input changes.
- **It does not take the mouse from the viewer.** If you have control on the phone, the agent is paused already.

## The QR code

The host prints the pairing link as a QR code too, if it listens on an address that a phone can reach. Nothing else changes: it is the same link, it works once, and it goes to the terminal only. There is no code in a file or a pipe, or in a window too small for all of it.

- **The `qrcode` crate makes the code, we draw it.** It has no dependencies without its image features. Its own drawing for terminals uses full blocks, which leave gaps where the font does not fill the line, so we paint the background instead. Black and white are set by number, because a theme can change the colours that have names.
- **Two squares share a character**, so that the code fits a window of 80 by 24. A font whose half block is not half a line high distorts it. We drew a terminal and gave it to Apple's Vision framework: it read the code in Menlo and Courier at normal line spacing, but not in Monaco, and in none of them at 1.2 times the spacing. No phone has tried it yet. If the camera does not find the code, use the link.

## Staying awake

A Mac that falls asleep takes the agent, the host and the network with it. So the host holds a macOS power assertion for each connected `wingseat claude` or `wingseat codex`, from before the agent starts until that connection ends. `pmset -g assertions` lists it under `wingseat`.

- **macOS lets go when the host's process ends**, also after a crash. There is no setting to put back.
- **The host holds it, not the launcher.** Ctrl-Z suspends the launcher, which would then keep the Mac awake after Stop. An agent that you suspend or leave idle does keep the Mac awake until it ends.
- **It prevents idle sleep only.** Apple's `IOPMLib.h` says that the system "may still sleep for lid close, Apple menu, low battery, or other sleep reasons".
- **The display may turn off, except while someone watches the screen.** Asking and allowing need no display. The picture does: Apple's `SCStream.h` says that no new frame is generated when "the display has gone blank", so the last one would stand still and look live. A second assertion therefore lasts as long as the capture, and ten seconds more if the picture ends or changes while the viewer stays. Holding it for as long as the agent runs would leave the screen lit, and perhaps unlocked, with nobody watching.

## Phone

The first real iPhone session worked and was uncomfortable. A finger covers what it points at, and a menu item is under 5 pt high when the whole Mac is in view. With the keyboard open, the picture had less than a fifth of the screen.

**The finger moves a pointer.** It works like the trackpad of a MacBook: slide anywhere to move, tap to click where the pointer is, tap and slide to drag, two fingers to scroll, a two-finger tap to right-click, pinch to zoom. A slow finger moves the pointer less than its own way and a quick one up to four times as far. The pointer is always drawn, and the picture follows it at the edges. Scrolling runs out after the fingers let go.

**Touch** in the bar switches to the other way with one tap: tap to click there, swipe to scroll, hold and slide to drag, hold and let go to right-click, two fingers to move and zoom the picture. [Screens](https://help.edovia.com/en/screens-5/features/cursor-control-modes-and-other-gestures), [Jump Desktop](https://support.jumpdesktop.com/hc/en-us/articles/216423503-Getting-Started-Jump-Desktop-Controls-and-Gesture-Reference), [Microsoft](https://techcommunity.microsoft.com/t5/security-compliance-and-identity/gesture-list-for-the-touch-and-mouse-pointer-input-modes-for-the/ba-p/248596) and [RustDesk](https://rustdesk.com/docs/en/manual/mobile/) offer the same two.

**The pointer is the default.** At the zoom you start with, a 22 px menu item is about 13 pt high on the phone, and Apple asks for 44. By direct touch you have to zoom in first, hit it, and zoom out again. The pointer goes there without covering it, and corrects itself before the click. A simulated thumb, with the error that [a study](https://research.google.com/pubs/archive/41645.pdf) measured, missed small targets by direct touch and not with the pointer. Direct touch was quicker for dragging something large. With exact fingers, [both do every task](MEASUREMENTS.md#the-phone-page-in-the-ios-simulator). None of this says how either feels in a hand.

**The page does not remember the choice** beyond its own life. It would need the browser's storage, which the page [uses only for the way back](THREAT_MODEL.md#coming-back-without-a-new-link), and not at all on the Mac itself. Changing it costs one tap.

**The view follows the pointer, not the text cursor.** While you type, the picture is large enough to read around the last place you pointed at. The Accessibility API could tell where the text cursor is, but many apps do not answer, so we would need this anyway.

**The picture gets the screen.** What you need with one thumb is in one row at the bottom, or beside the picture when the phone lies on its side. With the keyboard open, only a key row stays: Stop, the four modifiers, esc, tab and arrows. The typed text shows over the lower edge of the picture. On its side, the phone has room for only Stop beside the strip of picture. There are no settings.

**Requests wait out of sight while you have control.** The agent is paused then, and the button says how many wait: "Hand back (2 waiting)". The cards come back when you hand back, and only then can you deny one on a phone. Routine requests, such as reading a file, need no approval: those held during the pause go through on Hand back, without a question.

**Modifiers wait for one key.** Tap ⌘, then a key, a shortcut such as Copy, or a place on the picture. The next key does not have it any more. While ⌘ waits, the shortcuts take the place of the other buttons, and only Stop stays. Tapping a modifier also ends the open Korean syllable, or iOS would join the shortcut's letter to it.

**Typing compares the text field before and after**, whatever events led there. Safari on iOS reports no composition for Hangul: it deletes the syllable and inserts the new one for each letter ([what we saw](MEASUREMENTS.md#hangul-on-ios)). We hold back the syllable that is still open, for up to 0.6 s, so that the Mac gets finished ones. We send text as text, not as keys, and the Mac types it whatever its keyboard layout is. A click also moves the focus to a second field and back, because otherwise iOS goes on with the old syllable at the new place.

**Stop takes two taps, and the first one already works.** It pauses the agent, like Take control, as soon as the host has carried out the input sent before it. That is at once, except after [a long paste](THREAT_MODEL.md#what-it-does-not-protect-against). The second, 0.4 to 5 s later, kills the agent. A quicker one is taken for a double tap and does nothing. So a hurried tap is never wasted, and a stray one can be undone. The page asks for the pause even if the agent seems paused, because a tap on Hand back may still be on its way. A command that is already running goes on until the second tap. Stop does not scroll away with the shortcuts, and moves into the Session dialog while that is open.

Allow takes two taps rather than a long press. That works with a keyboard and a screen reader, and a double tap is too quick to count.

## Release

Releases are built for Apple silicon only, because we have no Intel Mac to test on. The job that runs other people's build scripts has no secrets and no write access. A second job signs, attests and publishes. Without the signing secrets the file name says `unsigned`.

A push to `main` that changes the program (`src/`, `web/` or the dependencies) is released by itself. `scripts/next-version.sh` raises the last number, and a bot commits that to `main`, so pull before you push again. For a larger step, change the version in `Cargo.toml` in the same push. Documents and tests make no release. A release that failed is tried again every three hours. The notes are the subjects of the commits, so write those for the people who use Wingseat.

`scripts/install.sh` runs the downloaded program once before it installs it, so one that macOS refuses never replaces one that works. It asks `sysctl` for Apple silicon, because `uname -m` says `x86_64` in a terminal under Rosetta. The checksum comes from the same place as the archive. It finds a broken download, not a forged one.

**What macOS does with the unsigned build.** Seen on 2026-12-24 on macOS 26.5.2 with Gatekeeper on, from a terminal session and from a launchd job:

- A file fetched by `curl` gets no `com.apple.quarantine` attribute, and `tar` adds none. macOS ran the program without a dialog. The first start took about 0.4 s, later ones 0.04 s or less.
- `spctl --assess` says `rejected`, with or without quarantine. It rates the file, but does not stop it from running without quarantine. We did not start a quarantined copy, as a browser would leave it, because that opens a dialog on the screen.
- "Unsigned" means that no known developer signed it. The linker adds an ad-hoc signature, and Apple silicon needs that: with it removed, macOS kills the program at once (`Killed: 9`).

A company's device management may be stricter. We tried one Mac.

## Media

- **str0m** does the WebRTC. It does no I/O of its own, so one task owns the connection, the socket and the frame queue without locks. It fitted the first time, so we did not try webrtc-rs.
- **The `objc2` bindings** reach ScreenCaptureKit and VideoToolbox directly. The `screencapturekit` crate is safer to call, but it adds a Swift build step.
- **H.264 Constrained Baseline** is the profile that every WebRTC browser has to support. HEVC needs a second path for negotiation and parameter sets, and at 3.4 Mbit/s there was nothing to gain, so we left it out.
- **The RTP timestamp is the capture time.** The browser reads it back for every frame and needs no other data to compute latency.
- **The bitrate follows the network**, up to 12 Mbit/s. str0m estimates what the network carries from when the packets arrive, and spreads the packets out to match. The encoder gets 80 % of the estimate. The rest is for what it overshoots, for repairs and for the WebSocket.
  - **A lower estimate counts only when the network is full.** Wi-Fi holds packets back for up to 0.1 s and then delivers them all. str0m takes that for a full network, and its estimate fell to 0.3 Mbit/s on a Wi-Fi that carries 12 with ease. So we also look at the round trips. If all of them took 50 ms longer than the quickest for half a second, or more than 10 % of the packets were lost, the lower estimate counts, and for five seconds after. Otherwise the picture keeps its bitrate and is not spread out. The rule is in `src/media/network.rs`.
  - **Probes stay small.** str0m finds out about a faster network with short bursts of up to twice the rate we ask for. When we asked for 50 Mbit/s, those bursts overran a 3 Mbit/s link and the estimate fell to 40 kbit/s. So after the first probe we ask for what the network is known to carry, and a fast one is found by doubling.
  - **After an overflow, the picture starts over.** When a network suddenly gets slower, packets are lost before anything can be measured. The browser then has nothing to show until the next keyframe, and Chrome asks for one only after three seconds. So the host does not wait for that. If more than 10 % of the packets get lost while others wait in a queue, or if packets wait 0.3 s and more for a while, it sends nothing for as long as the queue needs to empty. Then it sends a keyframe and lets str0m measure again from 1 Mbit/s.
    - The keyframe and the next second have little detail. VideoToolbox makes a keyframe of 128 kB at 1.1 Mbit/s, which would take a second to arrive. With a limit on the quality it is 34 kB.
    - A queue that is still there after a pause is taken for a longer route and does not count again, unless it grows.
    - The first three seconds do not count. str0m's first probes overflow a slow network too, and starting over then made the picture [older](MEASUREMENTS.md#a-sudden-drop) on a steady link.
  - **A picture that stands still is sent again**, for about two seconds. ScreenCaptureKit is silent then, so what the encoder left out or blurred to save bits would stay that way.
  - **A change after a pause gets no more bits than any other frame.** The encoder would otherwise spend what it saved up, on a frame that a slow link needs seconds for.
  - **The browser is told to wait 10 to 40 ms at most**, with the [playout delay](https://webrtc.googlesource.com/src/+/refs/heads/main/docs/native-code/rtp-hdrext/playout-delay/README.md) extension. We had set 0 from the start but never offered the extension, so it was not sent. When it was, Chrome showed [fewer frames](MEASUREMENTS.md#wi-fi) on a page that draws slowly.
- **Control uses the WebSocket**, not a WebRTC data channel. Approvals then keep working when the video fails, and one check covers one connection. Lost packets can delay a mouse event.

## More than one display

If the Mac has more than one display, a list at the top of the page chooses which one to watch and control. With one display there is no list. Mirrored displays count as one.

- **Another display is another WebRTC connection.** The page closes the old one and asks for a picture of the new display. That takes [a moment](MEASUREMENTS.md#several-displays), but no frame of the old display can arrive late and pass for the new one. Changing the source inside a connection would be quicker, and the page would have to guess which display each frame shows.
- **The page numbers its pictures, and every click, move and scroll carries the number of the one on the page.** The host accepts it only for the latest picture. So a tap that was on its way, or one on the old picture while the new one is loading, does nothing. A key carries no place and goes where the Mac's own keyboard would go.
- **The host looks up where the display is for each click.** You can rearrange displays meanwhile. If the display has another size, its picture no longer fits, so the click does nothing until there is a new one.
- **The page asks again when something changes.** The host looks once a second whether a display came, went or changed. If the one you watch is gone, the main one takes its place. If macOS cannot capture it yet, the page tries once more after two seconds.
- **A new process is asked for the scale of a display that was connected later.** macOS does not tell a process that is already running, and ScreenCaptureKit then takes a Retina display for one that is not. The picture had [half the width and height](MEASUREMENTS.md#several-displays). A run loop, a display callback and an empty reconfiguration did not help. Running the host as an AppKit application did, but that is a much larger change.
- **A finger scrolls by points, not by pixels of the video.** macOS scrolls by points, and the video of a Retina display has more pixels. How many more depends on the display, because the video is never wider than 3840. The mouse wheel needs none of this: the browser's px go to macOS as they are.
- **Held keys and buttons are let go first**, where they were pressed.
- **The host does not wait for the old capture to end**, because Stop and the answers to requests come over the same connection. A power assertion of ten seconds spans the change, or a display that only the old capture kept on could turn off.
- **It is a plain `<select>`.** The phone shows its own picker, and a keyboard and a screen reader can use it. On the phone's side it sits above Stop. With the on-screen keyboard open there is no room for it.
- **The names are numbers and sizes.** The name of a monitor would need AppKit, one more dependency.

## Rejected

- **Guessing which shell commands are safe.** `Bash` always asks. A parser that is wrong once is worse than a question.
- **Freezing the agent with SIGSTOP during a pause.** It would also stop a running command, but it leaves an interactive terminal in an unknown state. Holding the next call was enough.
- **Control granted from the browser alone.** The strategy asks for a separate grant, so it is given at the Mac.

## Known limits

- One viewer, one display at a time, no audio.
- The phone page [was tested](MEASUREMENTS.md#the-phone-page-in-the-ios-simulator) in the iOS Simulator and in desktop Chrome pretending to be a phone. Its present controls have not been on a real phone. Dictation and emoji have not run on iOS at all.
- With the phone on its side and its keyboard open, only a strip of the picture and Stop are left, without the key row. Turn the phone upright for shortcuts.
- A display that is already off is not turned on for a viewer. We have not tried what the page shows then.
- When the network suddenly gets much slower, the picture [stands still for about a second](MEASUREMENTS.md#a-sudden-drop) before it goes on. Where 2 % of the packets get lost, it stutters. The size and the frame rate do not adapt, only the bitrate.
- If ScreenCaptureKit ends the stream and no display has changed, the viewer is told and has to reload, which on the Mac itself or a LAN address needs a new link.
- Real input was confirmed on one Mac with a display that is not Retina. On a Retina display only clicks, a drag, a swipe and the mouse wheel were tested, and only on a [virtual one](MEASUREMENTS.md#several-displays).
