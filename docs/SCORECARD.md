# Scorecard

"Ten times better" means nothing until it is measured. These are the only places
we try to be clearly ahead, with the bar we hold ourselves to. A row stays
**unproven** until a reproducible result is linked here. No claim goes in the
README before that.

| What matters | Today elsewhere (docs checked 2026-12-22, apps not run) | Our bar | Status |
|---|---|---|---|
| Any agent, one approval screen | Claude and Codex each cover their own agents | Two vendors' agents through the same gate | unproven |
| Approval you can trust | Several projects confirm before risky actions; DeskDive requires a click on that PC | Zero runs after deny, timeout, disconnect or crash, over 1,000 randomised trials in CI | unproven |
| Approve in context | TailRemote shows the screen; no approval found in its docs | Request and live screen on one phone display; request to phone in 1 s or less, p95 | unproven |
| Human takes over | freefall and DeskDive pause on local input | Remote input pauses the agent in 100 ms or less, p95 | unproven |
| Screen latency | TailRemote claims about 12 ms p99 for its transport on its own benchmark. We will not beat that soon | 100 ms or less capture to display on LAN, median | unproven |
| First use | RustDesk normally needs an app on both ends | Install to first approval in 3 minutes or less, no account, watched with 5 outside people | unproven |

## Growth, in this order

1. Install success: 9 of 10 testers finish without help.
2. Reuse: 3 of 10 use it again after 7 days. Asked, not tracked; there is no telemetry.
3. Stars follow or they don't. We don't buy, trade or beg for them.
