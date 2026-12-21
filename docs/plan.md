# Acceptance cases

Use synthetic history for these tests. Some cases describe goals. Check the [current limits](sharing.md#trust-and-limits) before relying on recovery or sync.

| Experiment | Required outcome |
| --- | --- |
| Replay A and B in opposite order with duplicates and a missing middle batch | Same results after healing. No duplicate IDs. Incomplete status before healing. |
| Deliver a deletion marker before its record, then replay an old backup | The deleted event stays hidden. Unauthorised deletions are rejected. |
| Invite C and remove B | Verify intended future access and historical boundaries. Offline stale roster is flagged. |
| Two names for one writer, two writers named laptop, one future clock | Stable grouping, unambiguous selection and visible skew |
| Exclude newest host or filter on success | Latest remaining eligible execution wins, even after many duplicates |
| Kill concurrent writers during append, seal, rename and index rebuild | Recover acknowledged records or report explicit loss. No partial record accepted. |
| Locked key, hostile terminal text, oversized segment, scanner canary | No accidental execution, plaintext fallback, unbounded allocation or canary in reports |
| Restore on empty machine | Rebuild without original cache. Report the latest verifiable checkpoint and unavailable sources. |
