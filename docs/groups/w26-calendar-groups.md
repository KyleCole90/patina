# Wave 26 calendar and groups

Direct `Fallback(` sites fell from 14 to 0 in calendar and 22 to 0 in groups_collab (including conferences). Eportfolios stayed at 0. No sites remain in scope.

- 758d06daa08, 78a5b1c54e6, fec1d4188be and 9d6b92a1d25 added a private Drive fake, per-slot TLS and parity fixtures.
- dc274fe9f2f shared token, Drive and LTI lookups. 7eccc1ef12f ported document creation, editing, launch and LTI content items.
- dc274fe9f2f also removed an override helper too early, breaking the build. 4cbb09ad7a1 restored it. 007a2cca235 moved callers to override destruction and 26e4f421423 retired it after the callers landed.
- df316439e21 localized activity and conference notices and escaped Markdown titles.
- 23c46cdba42 covered conference forms, series, duplicates, account access, assignment due dates and JSON loading. It reused assignment saves, time parsing and HTML text extraction. No new crates.

## Verification on slot 14

- Gate 1 matched 74/74 in Rust, 0 proxies (12 tag, 3 locale, 25 calendar, 34 collaboration). Compared HTTP and public rows for writes, including denied and anonymous cases. Used notify-c normalization plus seed dates and random 40-character IDs keyed by row across stream copies.
- Gate 2 ran 1,891 examples in 66 files per mode. Rails failed one each in k5_dashboard_schedule_student and k5_dashboard_student. Rust passed after rerunning k5_dashboard_teacher (12 frame errors). Two 18-file reruns passed 843/843 each. Final calendar API passed 269/269.
- Gate 3 recorded 17,231 Rust requests, 0 proxies on the initial run. Reruns recorded 5,429, 5,367 and 321 respectively, all native. Route table passed 4/4.
- Gate 4 skipped tag override lookup. The teacher deletion returned 200 but left an active override, so the row comparison failed (0/1). Reverted and verified the source against rust-port.

| UTC start to last gate | Ruby + ERB group size (code) | Rust added / removed | Main delays |
| --- | --- | --- | --- |
| Dec 14 18:30 to Dec 15 08:52 | 14,322 (8,930) calendar and groups | +1,002 / −466 | Cargo queues, commit checks, assignment save guards |
