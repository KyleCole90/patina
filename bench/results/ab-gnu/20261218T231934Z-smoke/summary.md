# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: ab-gnu 20261218T231934Z-smoke

**Verdict: VALID**

Startup: 0.15 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 2506 | 480.3 | 29.3 | 289.7 | 665.1 | 0 | 7.35 | 6.44 | 0.05 | 0.20 | 1 | 378, 378 | 378 | valid |
| vus32-1 | 9807 | 484.8 | 29.9 | 289.5 | 675.3 | 0 | 8.27 | 6.81 | 0.05 | 0.19 | 1 | 394, 394 | 394 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 484.8 [484.8-484.8] | 29.9 [29.9-29.9] | 289.5 [289.5-289.5] | 675.3 [675.3-675.3] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 5.3 / 6.8 / 7.5, 1885 |
| graphql_get_assignments | 38.0 / 41.8 / 43.9, 1801 |
| conversations_unread | 6.5 / 8.2 / 9.2, 1605 |
| content_shares_unread | 5.8 / 7.3 / 8.4, 1215 |
| planner_items | 30.8 / 34.2 / 35.8, 585 |
| calendar_events | 279.0 / 289.7 / 294.5, 496 |
| course_sections | 45.6 / 50.2 / 52.0, 300 |
| assignment_groups | 329.3 / 348.7 / 368.3, 264 |
| course_users | 58.4 / 64.0 / 73.0, 228 |
| gradebook | 105.7 / 114.3 / 127.6, 197 |
| modules_page | 148.2 / 212.3 / 229.8, 201 |
| gradebook_submissions | 680.1 / 724.8 / 750.1, 172 |
| dashboard | 102.5 / 109.0 / 117.7, 153 |
| dashboard_cards | 46.9 / 51.5 / 53.2, 131 |
| course_home | 221.7 / 232.6 / 239.6, 107 |
| assignment_page | 146.2 / 184.0 / 212.0, 68 |
| discussion_page | 101.6 / 115.3 / 119.3, 75 |
| modules_api | 64.5 / 122.1 / 132.6, 64 |
| pages_api | 63.0 / 66.7 / 68.5, 57 |
| create_discussion_entry | 182.8 / 197.5 / 199.9, 62 |
| assignments_index | 91.5 / 97.9 / 102.0, 42 |
| grade_submission | 404.0 / 440.8 / 463.2, 32 |
| course_enrollments | 52.7 / 58.2 / 58.6, 24 |
| account_users | 70.7 / 75.8 / 76.1, 29 |
| discussion_topics_api | 122.1 / 125.5 / 125.7, 14 |
