# Measurements

Taken on 2026-12-22 on a Mac Studio (M4 Max, macOS 26.5) with a 1920x1080, 100 Hz display that is not Retina. Release build, Chrome 159, video at 1920x1080 with a 60 fps cap. Reproduce them with `bench/latency.mjs`.

## Capture to display

| Viewer | Source | Frames | Shown fps | p50 | p95 | Max | Clock error |
|---|---|---|---|---|---|---|---|
| Same Mac, Chrome window at 100 Hz | real screen | 829 | 55.3 | **31.3 ms** | 41.2 ms | 47.9 ms | ±0.05 ms |
| Same Mac, Chrome window at 100 Hz | test pattern | 818 | 54.5 | 37.6 ms | 44.5 ms | 50.1 ms | ±0.1 ms |
| MacBook Air on the LAN, Chrome window | test pattern | 557 to 634 | 37 to 42 | **85 to 87 ms** | 103 to 105 ms | 153 ms | ±3.3 ms |
| MacBook Air on the LAN, headless | test pattern | 397 | 26.5 | **38.9 ms** | 87.9 ms | 138 ms | ±2.6 ms |
| MacBook Air over Tailscale, headless | test pattern | 374 | 24.9 | 29.5 ms | 95.8 ms | 114.3 ms | ±3.7 ms |

The window on the Air is four 15 second runs in two sessions, 2,417 frames together, and shows the range. Every other row is one such run after a 3 second warm-up, and does not show how much runs differ. Those used commit `e0bac99`. Later commits changed how a lost picture is reported, not how frames are captured, encoded or sent.

**The Chrome window on the Air is the row that counts for the LAN.** The Air is an M1 with its built-in display, on macOS 26.5.1. It ran Chrome 159 with a temporary profile, and the window was in front. The page drew at 44 to 49 Hz and dropped 145 to 181 frames in each run of the first session. A run counts only if the window stayed in view and the screen was unlocked. One more was discarded because something covered the window, so the second session has a single run. Compare the same Mac at 38 ms: most of the difference arises on the Air or on the way there, and we did not find out where.

**The headless rows flattered us.** Their median is less than half, probably because Chrome without a window skips the work of showing the picture. We keep them as a warning. They drew at only 26 to 33 Hz. The test pattern skips ScreenCaptureKit, and a real screen was not measured on the Air. Neither was a real iPhone.

### Method

1. The host stamps each frame with its capture time and sends that as the RTP timestamp.
2. The page reads the timestamp back with `requestVideoFrameCallback` and compares it with `expectedDisplayTime`.
3. The page estimates the offset between the two clocks from the fastest WebSocket round trip. Half of that round trip is the largest possible error.

As a check, the test pattern draws its capture time into the picture. In the spike we printed ten samples. Nine agreed with the RTP timestamp to about 0.02 ms. One was 18 ms off, about one frame, probably because the video had moved on before we read the pixels.

ScreenCaptureKit stamps a frame with the time the Mac's own display will show it, a median of 5 ms after we already have the frame. Counting from there would hide those milliseconds. The host uses whichever is earlier, that stamp or the arrival.

### Not included

- Time from an app drawing to ScreenCaptureKit delivering the frame.
- Time from the browser's expected display time to light leaving the panel.
- Input latency, from a click in the browser to its effect on the Mac. See [A slow link](#a-slow-link).

The numbers above are from before the bitrate followed the network, and have not been taken again.

## A slow link

**The link is simulated.** `bench/link.mjs` passes all traffic between the page and the host through a queue of its own: 3 Mbit/s and 80 ms in each direction, so 160 ms for a round trip. A packet that would wait more than 250 ms is dropped. Mac Studio (M4 Max), headless Chrome 159, 2026-12-28. Other work kept the Mac busy. "Before" is v0.2.0 with the same test picture.

The picture is the test pattern with 1280x720 of grainy video in it, which takes all the bitrate it gets. The plain pattern needs only 0.18 Mbit/s and would prove nothing. The taps go to a test app, not to the Mac's mouse. "Acted on" is from the tap in the page to the click in that app. "Seen" is until the page shows the first picture taken after that. 100 taps per run, three runs each.

| | Before | Now |
|---|---|---|
| **3 Mbit/s, 80 ms** | | |
| Picture | none within 20 s | 48 to 54 fps, 2.3 to 2.4 Mbit/s |
| Longest time between two pictures | | **50 to 67 ms** |
| Age of the picture, p50 / p95 | | 119 to 125 / 138 to 216 ms |
| Tap acted on, p95 | | **92 to 93 ms** |
| Tap seen, p50 / p95 | | 215 to 220 / 243 to 306 ms |
| **No limit, no delay** | | |
| Picture | 47 to 58 fps, 12 Mbit/s | 56 fps, 12 Mbit/s |
| Age of the picture, p50 / p95 | 26 to 30 / 37 to 40 ms | 25 to 27 / 36 to 37 ms |
| Tap acted on, p95 | 9 to 11 ms | 9 to 11 ms |
| Tap seen, p50 / p95 | 41 to 43 / 55 to 71 ms | 36 to 40 / 51 to 58 ms |
| Host CPU, of one core | 15 to 19 % | 15 to 20 % |

**It was never the taps that suffered.** They go up, and the picture comes down. With a queue of 1000 ms, "before" got one picture through and then stood still, and still acted on taps within 108 ms, p95. The human tapped on a picture from long ago.

Other links:

| Link | Runs | Tap acted on, p95 | Between pictures, p95 / longest | Picture |
|---|---|---|---|---|
| 3 Mbit/s, queue of 1000 ms | 1 | 92 ms | 33 / 67 ms | 45 fps |
| 3 Mbit/s, plain test pattern | 1 | 92 ms | 33 / 50 ms | 47 fps |
| 3 Mbit/s, 2 % of packets lost | 2 | 92 ms | 183 to 200 ms / **0.7 to 1.2 s** | 18 to 19 fps |

**A screen that stands still.** With `--slides`, the picture changes every 2 s and nothing comes in between. Detail is the mean difference between neighbouring pixels in the grain, just before the next change.

| Link | Build | Shown after, p50 / longest | Detail |
|---|---|---|---|
| No limit | before | 560 / 1051 ms | 3.4 |
| No limit | now | **140 / 198 ms** | **20.6** |
| 3 Mbit/s, 80 ms | now | 533 / 2539 ms, blurred at first | 16.9 |

These times include up to 50 ms and more for reading the pixels. The host's CPU went from 0.2 to 1.6 % of a core.

**What this does not show.** TCP bytes are never lost on this link, they only wait. The two directions do not take capacity from each other, as they do on Wi-Fi. Everything in this section ran on one Mac, without a window. The real screen, a mobile network and a real iPhone were not measured with this build. Neither was a steady link below 1.5 Mbit/s.

### A sudden drop

**Simulated too**, with `bench/link.mjs --rate 10 --drop-to 1.5`: the link falls from 10 to 1.5 Mbit/s halfway through. 80 ms in each direction, a queue of 250 ms, grainy video. "Before" is v0.2.3. 2026-12-28, both builds side by side, 60 taps per run.

Where the time went in one freeze of v0.2.3 (times from the drop):

| Time | What happened |
|---|---|
| 0.05 s | The queue is full. The host still sends 8 to 10 Mbit/s, and the link drops most of it |
| 0.3 s | The last picture. The browser lacks packets for all the later ones |
| 0.7 s | str0m's estimate falls for the first time, from 9.9 to 3.8 Mbit/s. It is below 1.5 at 1.4 s |
| 3.4 s | Chrome asks for a keyframe. Until then the host sent 60 frames a second that nobody could decode |
| 3.4 to 4.3 s | The keyframe of about 120 kB is on its way, and some of its packets are lost too |
| 6.4 s | Chrome asks again |

No frames waited in the host. Now the host pauses at about 0.6 s, for 0.25 s, and then sends a small keyframe without being asked.

| Link | Runs of each | | Before | Now |
|---|---|---|---|---|
| **10, then 1.5 Mbit/s** | 6 | Longest time between two pictures | 4.0 to 7.0 s | **0.47 to 0.97 s** |
| | | Picture | 26 to 38 fps | 47 to 54 fps |
| | | Tap seen, p95 | 3.6 to 6.6 s | 0.37 to 0.54 s |
| **3 Mbit/s, steady** | 12 | Longest time between two pictures, median / worst | 83 / 783 ms | 50 / 500 ms |
| | | Tap acted on, p95 | 92 to 95 ms | 92 to 95 ms |
| | | Age of the picture, p50 / p95, medians | 121 / 185 ms | 118 / 193 ms |
| | | Picture | 42 to 54 fps | 42 to 55 fps |
| **3 Mbit/s, 2 % lost** | 6 | Longest time between two pictures | 0.5 to 1.3 s | 0.25 to 0.8 s |
| | | Picture | 13 to 22 fps | 16 to 21 fps |
| **No limit, no delay** | 6 | Picture | 45 to 57 fps | 44 to 57 fps |
| | | Age of the picture, p50 / p95 | 19 to 28 / 29 to 38 ms | 18 to 24 / 27 to 35 ms |

With 2 % loss the runs differ a lot, and nothing in the change is meant for it. We do not count that as a gain.

Other drops from 10 Mbit/s, three runs of each build. The number is the longest time between two pictures:

| Then | Delay | Queue | Before | Now |
|---|---|---|---|---|
| 5 Mbit/s | 20 ms | 250 ms | 0.7 to 3.1 s | 0.05 to 0.33 s |
| 3 Mbit/s | 80 ms | 250 ms | 3.4 to 3.6 s | 0.7 to 0.8 s |
| 1 Mbit/s | 30 ms | 100 ms | 3.6 to 3.8 s | 0.7 to 0.9 s |
| 1.5 Mbit/s | 80 ms | 1000 ms | 3.9 to 5.7 s | **1.02 to 1.05 s** |

- **Earlier figures were too low.** This page used to say 3.5 to 5.8 s. The bench did not count a freeze that was still going on when the run ended. Now it does.
- **An earlier state of this change made the steady link worse.** str0m's first probes overflow a link of 3 Mbit/s, so in half of the runs the picture started over within 1.3 s. Those pictures were about 15 ms older at p50 for the rest of the run. Now the first three seconds do not count.
- **Steady 3 Mbit/s still has a rare pause** of 0.4 to 0.8 s, in both builds. In the one we traced, str0m had measured more than the link carries.

## Wi-Fi

**This network is real.** The host ran on the Mac Studio and the page in headless Chrome on a MacBook Air on Wi-Fi, over Tailscale, with `bench/latency.mjs --headless --link`. 2026-12-28, eight pairs of runs of 10 s for each picture, the two builds in turn. A ping took 7 to 99 ms, 22 on average.

| | Before | Now |
|---|---|---|
| **Grainy video** | | |
| Frames that arrived and were decoded | 62 to 63 a second | 62 to 63 a second |
| Frames shown | 24.8 to 25.3 fps | 22.5 to 26.3 fps |
| Age of the picture, p50 | 55 to 75 ms | **36 to 51 ms** |
| Age of the picture, p95 | 104 to 126 ms | 106 to 115 ms |
| Bitrate | 12 Mbit/s | 12 Mbit/s, in one run 9.3 with a pause of 0.3 s |
| **Plain test pattern** | | |
| Frames that arrived and were decoded | 60 to 61 a second | 60 a second |
| Frames shown | 22.7 to 25.1 fps | 22.5 to 26.0 fps |
| Age of the picture, p50 | 29 to 48 ms | 27 to 50 ms |
| Age of the picture, p95 | 74 to 99 ms | 91 to 100 ms |

**The Air limits the frames shown, not the network.** Its headless Chrome drew even an empty page at only 10 to 26 Hz. The Studio's drew it at 60.

An earlier state of this branch did worse than v0.2.0 on this network, for two reasons:

- **Wi-Fi looked like a full network.** It delivers packets in bursts, and str0m's estimate fell to 0.3 Mbit/s and less. With grainy video sent to the Air and back (`bench/link.mjs --echo`), the page on the Studio got 22 to 42 fps at 0.3 to 3 Mbit/s, with pauses of up to 1.2 s. v0.2.0 got 51. Now a lower estimate needs [more evidence](DESIGN.md#media). In six pairs on that path, both builds received 62 to 63 frames a second, and showed 43 to 51 (before) and 46 to 48 (now).
- **The browser was told to show each frame at once.** Where the page draws slowly, Chrome then showed fewer. On the Air with grainy video, three to seven runs each:

| Shortest / longest wait | Shown | Age, p50 |
|---|---|---|
| v0.2.0, not told | 25 to 27 fps | 60 to 68 ms |
| 0 / 0 ms | 15 to 22 fps | 19 to 23 ms |
| 0 / 20 ms | 10 to 11 fps | 25 to 31 ms |
| 10 / 10 ms | 23 to 24 fps | 23 to 31 ms |
| **10 / 40 ms**, in use | 25 fps | 39 to 53 ms |

On the Studio's page, which draws at 60 Hz, 0 / 0 did not cost any frames, and the picture was 11 to 14 ms old on a link without a limit. We chose the value that loses no frames on either.

The six pairs and the table are from builds that differ from the final one only in these waits. Nobody looked at a visible window on the Air.

**After the change for [a sudden drop](#a-sudden-drop)**, the same check again: v0.2.3 and the new build in turn, eight pairs of runs of 10 s for each picture, 2026-12-28.

| | v0.2.3 | Now |
|---|---|---|
| **Grainy video** | | |
| Frames that arrived and were decoded | 62 to 63 a second | 62 to 63 a second |
| Frames shown | 23.5 to 27.1 fps | 23.9 to 28.5 fps |
| Age of the picture, p50 | 28 to 47 ms | 32 to 49 ms |
| Age of the picture, p95 | 95 to 115 ms | 92 to 109 ms |
| Longest pause | 122 to 214 ms | 126 to 182 ms |
| Bitrate | 12 Mbit/s | 12 Mbit/s, in one run 9.9 |
| **Plain test pattern** | | |
| Frames that arrived and were decoded | 60 to 61 a second | 60 a second |
| Frames shown | 22.7 to 25.2 fps | 22.1 to 27.4 fps |
| Age of the picture, p50 | 31 to 44 ms | 30 to 40 ms |
| Age of the picture, p95 | 85 to 98 ms | 84 to 102 ms |

In three more runs of 40 s with a log, the picture never started over. No packet was lost and the longest round trip was 131 ms. So this shows that a good Wi-Fi is left alone, not what happens on a bad one. A real network that suddenly gets slower was not measured.

## Several displays

2026-12-28. **No real second monitor was used, here or below.**

`bench/displays.mjs` has macOS add virtual displays, which it then captures and clicks on like any other. It passed once, on a virtual Mac of GitHub's with macOS 26, with the page in headless Chrome on the same machine. Each display was clicked in five places, four of them near the corners:

| Display | Place of its corner | Farthest click from its target | One pixel of the page |
|---|---|---|---|
| Main, 1920x1080, not Retina | 0, 0 | 1.2 points | 1.5 points |
| 1512x982, **Retina** | **-1512, -200** | 1.6 points | 1.3 points |
| 1600x900, not Retina | 100, **-900** | 1.0 points | 1.3 points |
| The Retina one after a change to 1280x800 | **-1280, -200** | 1.1 points | 1.1 points |

The new picture was there after 573 to 2576 ms. In the same run a drag that was going on during a change ended on the display where it began. A display was unplugged while it was watched and a request waited: the request could still be denied, and the main display came back.

**Scrolling.** The same script swipes up by 300 px on the page, lets the finger rest, and reads how far a scroll view of AppKit's moved on that display. "Before" is v0.2.2. One run each, on GitHub's virtual Macs:

| Display | Video before | Swipe before, in px of the page | Video now | Swipe now |
|---|---|---|---|---|
| 1512x982, Retina, there before Wingseat started | 3024x1964 | **599.8** | 3024x1964 | 300.3 |
| 2048x1152, Retina, there before Wingseat started | 3840x2160 | **562.5** | 3840x2160 | 300.0 |
| 1512x982, Retina, connected later | **1512x982** | 300.3 | 3024x1964 | 300.3 |
| 1280x800, Retina, connected later | **1280x800** | 300.2 | 2560x1600 | 300.2 |
| 2048x1152, Retina, connected later | **2048x1152** | 300.0 | 3840x2160 | 300.0 |
| 1920x1080, not Retina | 1920x1080 | 300.0 | 1920x1080 | 300.0 |
| 1600x900, not Retina, connected later | 1600x900 | 300.0 | 1600x900 | 300.0 |

A mouse wheel turned by 300 px moved the content 300 points on each of them, before and now. We did not measure how far the content glides after a quick swipe, two fingers in Pointer mode, or a page that is zoomed in.

The rest is from a Mac Studio (M4 Max) with one 1920x1080 display that is not Retina. Where it says "made up", the host was told about displays that do not exist, drew a test pattern for each, and passed the clicks to a test instead of to macOS.

| | Result |
|---|---|
| Another display, made up, page on a MacBook Air over Wi-Fi, 20 times | 136 to 374 ms until the new picture |
| The real display again, on the same Mac, 6 times | 166 to 550 ms |
| The displays stay on during that | in all 180 samples |
| And may sleep after the viewer has gone | within 11.5 s |

With one display the video path should be what it was. We compared it with v0.2.1 over the same Wi-Fi, in three pairs of runs of 8 seconds, taking turns, with the test pattern and headless Chrome:

| | v0.2.1 | Now |
|---|---|---|
| Shown | 24.9 to 25.5 fps | 20.9 to 25.1 fps |
| Decoded | 60 fps | 60 fps |
| Age of the picture, p50 | 40 to 42 ms | 30 to 37 ms |
| Age of the picture, p95 | 90 to 93 ms | 96 to 103 ms |

That is no clear difference: one number is better, one worse, and three short runs cannot tell.

## Reload

`bench/reload.mjs` in headless Chrome 159 on the MacBook Air, over Tailscale. Five reloads, each followed by a check for a picture, took 166 to 418 ms from the start of the reload until the page was watching again. This is a check that it works, with too few samples for a percentile. A tab whose process was killed came back too, which is the closest we have to a phone that discards a tab. That was commit `01b3919`. The same check passed again at `3339626`, with reloads of 178 to 440 ms, including Ctrl-\ in the host's terminal.

On a real iPhone, in Safari over Tailscale, two sessions ran at `3339626`. The first paired from the link and showed the test pattern. After the page had gone to the background, the host ended the connection and denied the 20 requests that followed, because nobody was watching. In the second, on 2026-12-23, the user allowed one real request, and the page came back without a new link after its connection had dropped. We do not know whether a lock or a reload dropped it. The user found the controls of that build uncomfortable. The controls since then have not been on a real phone.

## Away and back over Tailscale

`bench/away-remote.mjs`, with v0.2.0 on a Mac Studio and headless Chrome on the MacBook Air. Each round asked once, stopped every process of the browser for 19 to 86 s, and asked again 14 s after the first time. In all 20 rounds the host counted the browser as gone and held both requests. Both were on the page 1.6 to 2.6 s after the browser went on. The Allow and the Deny given then each reached the right request. After that the browser stayed away for 140 s: the request was denied 120.3 s after it was asked, and nothing was left to allow.

A stopped browser keeps its connections open and silent. It does not show what iOS does to a page behind a lock screen, so a real iPhone is still to be tried.

## Approval and pause

Release build with the test pattern, 200 rounds per run, three runs each. The page ran in headless Chrome 159 at iPhone size. The Air was connected over Tailscale, directly and not through a relay. The table shows the range over the three runs. Reproduce with `bench/approval.mjs`.

| What | Viewer | p50 | p95 | Slowest |
|---|---|---|---|---|
| Request on the page | same Mac | 17 ms | 18 to 23 ms | 39 ms |
| Request on the page | MacBook Air | 35 to 41 ms | **117 to 140 ms** | 304 ms |
| Agent paused | same Mac | 16 ms | 17 ms | 18 ms |
| Agent paused | MacBook Air | 24 to 25 ms | **46 to 57 ms** | 160 ms |

Every number is a round trip on a single clock, so it is an upper bound:

- **Request on the page** runs from starting the real hook process until it has exited again. In between, the page drew the card and answered Deny. All 1,200 denied calls stayed blocked.
- **Agent paused** runs from the click on **Take control** until the page has drawn the answer. The host closes the gate before it answers. A command that is already running goes on.

Neither covers a mobile network or a real phone. The time the agent itself takes to start its hook is not included.

## Someone at the Mac

Release build with `--pause-on-local-input`, on the Mac that runs the agent. The page ran in headless Chrome on the same Mac. One run each.

**Wingseat's own input.** In 100 rounds the page took control, moved the pointer, pressed and released Shift, scrolled, and handed back at once. None of them paused the agent. A build that posts its input where the hardware's comes in, as Wingseat does without the option, paused it in all 100, so the bench would have noticed.

**Posted events.** Another process posted 60 mouse events where the hardware's come in. From the event to the page knowing that the agent is held: p50 9 ms, p95 20 ms, slowest 22 ms. Reproduce both with `bench/local.mjs` on a Mac that nobody uses.

**Real use.** `bench/local.mjs --by-hand` posts nothing and reads only how many events macOS has counted. Somebody was working at the Mac at the time. After each rest of 0.3 s or more, we took the time from the next event to the page knowing that the agent is held. All 14 times paused the agent: p50 6 ms, p95 and slowest 16 ms. The bench itself looks for the event about every 2 ms, 13 ms at worst, so the true times can be longer by that much. We did not see which kind of event came first, or from which device.

## Real input

`bench/input.mjs` drives the page and watches a window of its own on the Mac's 1920x1080 display. In the one run so far, the cursor landed 1.4 points from its target. A double click, a drag, a scroll, a letter, a shifted digit, and "안녕 👋" sent as on-screen keyboard text all arrived. We did not try other keyboard layouts or a Korean input method.

One message from the page can hold 64 KB. Typing that much took 0.21 seconds as a single line (6,500 events) and 2.3 seconds as lines of one letter (87,200 events), which is the worst case. That is one run of `cargo test --release --lib longest_paste -- --ignored --nocapture`. It posts to its own process, not to the front window, which may take a different time.

## Random sessions

`cargo test --test random` plays 5,000 random sessions of 80 steps against the gate, in a few seconds. They make 97,950 simulated calls: 1,619 ended in a simulated delivery, 81,513 were refused, and the rest were withdrawn, routine or unfinished. The test found no delivery without a simulated Allow for that very call. A crash is the gate being dropped. These trials cover the gate, not the processes around it: no agent, hook or tool runs. `tests/safety.rs` and `bench/agents.mjs` cover those with a few fixed cases each.

## Cost

| Source | Received bitrate | Host CPU, of one core |
|---|---|---|
| Real screen, mostly still, one small animation | 3.4 Mbit/s | 5.1 % |
| Test pattern | 0.18 Mbit/s | 11.1 %, including drawing the pattern |

The CPU figure covers the host process only. ScreenCaptureKit and VideoToolbox also work in system processes that it leaves out. We did not measure full-screen video or fast scrolling.

## Picture on a phone

`bench/phone.mjs` gives the page the size that Safari leaves it on a 393x852 iPhone, going by the iOS 26.5 Simulator. This is how much of the phone's screen shows the Mac while you have control. "Before" is commit `580365a` at the same sizes.

| Phone | Before | Now |
|---|---|---|
| Upright | 25.9 % | **68.8 %** |
| Upright, keyboard open | 17.8 % | **39.6 %** |
| On its side | 15.8 % | **57.2 %** |
| On its side, keyboard open | 0 % | 14.5 %, and Stop |

The height in the last row, 75 px, is an estimate. With a tab bar, the simulator left only 32.

More picture also means less of the Mac at a time: it now starts filled instead of whole. Pinch out to see all of it.

## The phone page in the iOS Simulator

**These are results from a simulator, not from a phone.** `bench/ios.mjs` runs the page in Mobile Safari in an iPhone 17 Pro with iOS 26.5, against the real host and the real hook. XCTest puts one or two fingers on the glass and on the Korean and English on-screen keyboards. On the Mac, a test app with a text view, a list and files to drag reports what arrived. With the bitrate that [follows the network](#wi-fi), all 25 passed on 2026-12-28, the last of them with displays that the test makes up.

| What | Pointer | Touch |
|---|---|---|
| Click a 160x22 px menu item: one click, on it | passes | passes |
| Put the caret into a word | passes | passes |
| Double click: exactly one | passes | passes |
| Right click | passes | passes |
| Select a line, copy it and paste it with ⌘ | passes | passes |
| Scroll a list | passes | passes |
| Drag a file into a folder | passes | passes |

These pass too, once each per run:

- Typing, in pointer mode only. "안녕하세요 단테입니다", "값진 닭볶음탕 괜찮아" and "한글 English 123" arrive as typed, on three lines. Then 123 is deleted.
- Delete inside a syllable, at once and after a pause. ⌘ with a letter right after an open syllable.
- Turning the phone, with and without the keyboard.
- Reading a request, allowing it with two taps, denying it. Stop with one tap, and with two. Its first tap pauses the host also over the open Session, and on the side with ⌘ waiting or the keyboard open.
- Going to the background for 3 and 12 seconds, and a locked screen for 12 seconds. After 12 seconds nobody watches and a request is held. The page then comes back by itself, with a picture and the request.
- A reload. On the same Mac it needs a new link, as intended.

The simulator lets a page in the background go on, so the script stops Safari's page process for that time.

**Request to card and back.** 100 rounds per run, with a debug build. Over all runs so far, some of them on a busy Mac: 17 ms p50, 17 to 33 ms p95, and 277 ms for the slowest. That covers starting the hook process, drawing the card, answering Deny and the end of the process. There is no network in it.

What the first runs found, now fixed:

- In Touch mode a scroll went to the place where the cursor had been, not to the finger.
- ⌘ and a letter right after a Korean syllable did nothing, because iOS joined the letter to the syllable.
- ⌘ without the keyboard put Paste outside the screen. A tap where it should be opened the keyboard.
- Turning the phone while typing shrank the picture to a thumbnail, and left no Stop button.
- A swipe past the end of a long command made Safari bounce the whole page. Allow, which has to stand still first, then ignored taps for over a second.

**What this does not show.** The fingers are exact and unhurried, about 0.3 s from tap to tap, so it says nothing about comfort, speed or how often a thumb misses. Events go to the test app by process, which leaves the Mac's own mouse alone, so macOS does not choose the window under the cursor; the test app imitates that for scrolling. `bench/input.mjs` posts to the whole Mac. The picture is the test pattern. A phone's network, dictation, emoji, autocorrect and the way iOS itself suspends Safari are missing. So is a reload that comes back by itself, which needs another device on the tailnet.

## Hangul on iOS

We tapped the keys of the Korean on-screen keyboard in Safari in the iOS 26.5 Simulator and recorded the page's events. 하나 arrived like this, without any composition event:

| Key | Events | Field |
|---|---|---|
| ㅎ | insert ㅎ | ㅎ |
| ㅏ | delete, insert 하 | 하 |
| ㄴ | delete, insert 한 | 한 |
| ㅏ | delete, insert 하나 | 하나 |

Delete inside a syllable takes the last letter off in the same way. A paste is one event with the whole text. [WebKit bug 274700](https://bugs.webkit.org/show_bug.cgi?id=274700) reports the missing composition events too. If the page empties its field, the keyboard still remembers the open syllable, and the next letter deletes a character that is not part of it.

Safari also sends mouse events after a tap whose `pointerdown` was cancelled, which Chrome does not. The page at `580365a` clicked twice for every tap because of that. It now cancels `touchstart`, and the simulator shows one click.

`web/typing.test.js` replays the recorded events. Not seen on iOS: emoji, dictation, and autocorrect in English.

## Text on an iPhone

We rendered the page at iPhone size (393x852 points, 3x) in desktop Chrome and looked at the test pattern.

| Text on the Mac | Size in portrait | Size in landscape |
|---|---|---|
| 11 px | 2.3 pt | 3.4 pt |
| 13 px | 2.7 pt | 4.0 pt |
| 16 px | 3.3 pt | 4.9 pt |
| 26 px | 5.3 pt | 8.0 pt |

The encoder is not the limit. Every size down to 11 px, Hangul included, came through without visible artefacts. The physical size is the limit. With the whole 1080p screen in view, editor text is too small to read comfortably, so the page starts zoomed in once you have control. The approval card is separate from the video and uses 13 pt text.
