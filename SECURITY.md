# Security

Wingseat shows a screen, injects input and answers approval requests, so please
treat any bypass as serious.

**Report privately** with "Report a vulnerability" on this repository's Security
tab. Don't open a public issue. Remove screen contents, tokens, host names and
IP addresses from your report.

You get an acknowledgement within 3 days and an assessment within 10. We publish
an advisory with the fix and credit you if you wish.

Especially interesting:

- an action that runs without a human's approval, or after a refusal
- an agent process that can approve its own request
- viewing or input without pairing, including from another website
- control that survives Stop, takeover, disconnect or device removal

Known limits are in `docs/THREAT_MODEL.md`. Only the latest release gets fixes.
