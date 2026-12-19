# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rust-musl 20261218T170305Z-smoke

**Verdict: VALID**

Startup: 0.46 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 189 | 29.6 | 75.4 | 1101.9 | 2309.0 | 0 | 0.98 | 0.63 | 0.01 | 0.04 | 1 | 238, 238 | 232 | valid |
| vus8-1 | 671 | 30.7 | 49.7 | 1293.6 | 2637.0 | 0 | 1.35 | 0.69 | 0.01 | 0.03 | 1 | 247, 247 | 240 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 30.7 [30.7-30.7] | 49.7 [49.7-49.7] | 1293.6 [1293.6-1293.6] | 2637.0 [2637.0-2637.0] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 10.4 / 21.2 / 57.0, 120 |
| graphql_get_assignments | 72.5 / 110.8 / 142.8, 132 |
| conversations_unread | 11.2 / 20.8 / 24.3, 118 |
| content_shares_unread | 11.2 / 52.6 / 141.0, 93 |
| planner_items | 56.3 / 88.5 / 106.9, 39 |
| calendar_events | 881.9 / 1087.9 / 1118.5, 40 |
| course_sections | 82.6 / 245.3 / 369.1, 24 |
| assignment_groups | 1061.8 / 1413.5 / 1440.2, 18 |
| course_users | 236.0 / 589.9 / 771.9, 11 |
| gradebook | 629.4 / 1083.3 / 1144.4, 10 |
| modules_page | 2240.7 / 2783.8 / 2933.9, 12 |
| gradebook_submissions | 2627.7 / 3042.2 / 3071.5, 12 |
| dashboard | 159.2 / 194.6 / 208.7, 12 |
| dashboard_cards | 92.4 / 119.1 / 121.5, 2 |
| course_home | 894.0 / 967.7 / 974.2, 3 |
| assignment_page | 1147.3 / 2075.5 / 2245.8, 5 |
| discussion_page | 1241.1 / 1461.1 / 1492.7, 5 |
| modules_api | 1915.1 / 2073.2 / 2091.0, 5 |
| pages_api | 228.8 / 275.0 / 278.7, 4 |
| create_discussion_entry | 2305.8 / 2305.8 / 2305.8, 1 |
| assignments_index | 564.6 / 564.6 / 564.6, 1 |
| grade_submission | 2200.9 / 2200.9 / 2200.9, 1 |
| course_enrollments | 0.0 / 0.0 / 0.0, 0 |
| account_users | 150.5 / 163.0 / 164.1, 2 |
| discussion_topics_api | 518.9 / 518.9 / 518.9, 1 |
