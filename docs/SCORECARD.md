# Scorecard

"Ten times better" means nothing until it is measured. These are the only places
we try to be clearly ahead, with the bar we hold ourselves to. A row stays
**unproven** until a reproducible result is linked here. No claim goes in the
README before that.

| What matters | Today elsewhere (docs checked 2026-12-22, apps not run) | Our bar | Status |
|---|---|---|---|
| Any agent, one approval screen | Claude and Codex each cover their own agents | Two vendors' agents through the same gate | **proven** for Claude Code 2.1.354 and Codex 0.177.4 by [`bench/agents.mjs`](../bench/agents.mjs): shell, file edit and MCP call, allowed and denied. Rerun after the hook setup changed in milestone 1. Codex has [gaps of its own](THREAT_MODEL.md#what-it-does-not-protect-against) |
| Approval you can trust | Several projects confirm before risky actions; DeskDive requires a click on that PC | Zero runs after deny, timeout, disconnect or crash, over 1,000 randomised trials in CI | **proven for the gate only**: 0 wrong ones among 1,619 simulated deliveries, 81,513 refusals, 5,000 random sessions in CI ([method](MEASUREMENTS.md#random-sessions)). No agent or tool runs in them, and a crash is simulated by dropping the gate. The processes around it have fixed tests, not random ones |
| Approve in context | TailRemote shows the screen; no approval found in its docs | Request and live screen on one phone display; request to phone in 1 s or less, p95 | unproven on a real phone, where one request has been allowed but not timed. 117 to 140 ms p95 to another Mac over Tailscale, at phone size ([method](MEASUREMENTS.md#approval-and-pause)) |
| Human takes over | freefall and DeskDive pause on local input | Remote input pauses the agent in 100 ms or less, p95 | **proven** from another Mac over Tailscale: 46 to 57 ms p95 from pressing **Take control** ([method](MEASUREMENTS.md#approval-and-pause)). Input at the Mac itself pauses only with an [option](DESIGN.md#someone-at-the-mac): [20 ms p95](MEASUREMENTS.md#someone-at-the-mac) with posted events, 16 ms in 14 uses by the person working there, and never by our own input in 100 rounds |
| Screen latency | TailRemote claims about 12 ms p99 for its transport on its own benchmark. We will not beat that soon | 100 ms or less capture to display on LAN, median | **proven** for a test pattern in a Chrome window on a MacBook Air: 85 to 87 ms median, 103 to 105 ms p95 ([method](MEASUREMENTS.md#capture-to-display)). Not measured there with a real screen, or on a phone |
| Control from a phone | Screens, Jump Desktop, Microsoft's client and RustDesk offer a touch and a pointer mode; no published success rates found | On a real iPhone, 10 tries each: click a menu item (4 s), put the cursor inside a word (5 s), copy and paste a line (15 s), type a 20-character Korean sentence (20 s), scroll to a file and drag it into a folder (12 s). At least 9 of 10 right without a wrong click or a correction, and the median within the time. One miss fails the row | **unproven**. Nobody has run it. The [simulator](MEASUREMENTS.md#the-phone-page-in-the-ios-simulator) does each of these with exact fingers, which does not count |
| First use | RustDesk normally needs an app on both ends | Install to first approval in 3 minutes or less, no account, watched with 5 outside people | unproven |

## Growth, in this order

1. Install success: 9 of 10 testers finish without help.
2. Reuse: 3 of 10 use it again after 7 days. Asked, not tracked; there is no telemetry.
3. Stars follow or they don't. We don't buy, trade or beg for them.
