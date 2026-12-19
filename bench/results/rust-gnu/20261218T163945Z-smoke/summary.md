# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rust-gnu 20261218T163945Z-smoke

**Verdict: INVALID** (vus8-warmup: 60 unexpected responses; vus8-1: 179 unexpected responses; probe: FAIL (7 problems in 75 requests))

Startup: 0.33 s from container start to the first good `release_notes_unread` response.
Probe: FAIL (7 problems in 75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 258 | 45.6 | 31.4 | 832.4 | 1345.5 | 60 | 0.63 | 0.75 | 0.01 | 0.04 | 1 | 356, 356 | 354 | INVALID |
| vus8-1 | 916 | 45.1 | 31.8 | 839.5 | 1499.8 | 179 | 0.95 | 0.94 | 0.01 | 0.04 | 1 | 371, 371 | 371 | INVALID |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 45.1 [45.1-45.1] | 31.8 [31.8-31.8] | 839.5 [839.5-839.5] | 1499.8 [1499.8-1499.8] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 11.8 / 22.8 / 32.9, 169 |
| graphql_course_work | 42.9 / 137.9 / 211.9, 176 |
| conversations_unread | 15.2 / 31.4 / 38.9, 159 |
| content_shares_unread | 13.5 / 26.2 / 47.6, 116 |
| planner_items | 83.2 / 124.6 / 146.0, 56 |
| calendar_events | 646.8 / 850.0 / 960.2, 50 |
| course_sections | 123.9 / 253.2 / 320.6, 29 |
| assignment_groups | 782.8 / 1008.2 / 1143.3, 30 |
| course_users | 173.3 / 273.5 / 292.7, 17 |
| gradebook | 372.4 / 639.7 / 670.8, 16 |
| modules_page | 666.0 / 1380.8 / 1392.3, 19 |
| gradebook_submissions | 1469.2 / 2180.7 / 2210.0, 16 |
| dashboard | 277.5 / 391.9 / 410.6, 15 |
| dashboard_cards | 109.6 / 155.9 / 165.8, 6 |
| course_home | 623.1 / 721.9 / 727.3, 6 |
| assignment_page | 651.6 / 1010.3 / 1024.4, 6 |
| discussion_page | 410.7 / 946.2 / 981.5, 7 |
| modules_api | 555.0 / 1008.4 / 1014.8, 5 |
| pages_api | 148.0 / 347.5 / 390.0, 6 |
| create_discussion_entry | 719.8 / 1017.1 / 1043.5, 3 |
| assignments_index | 672.6 / 672.6 / 672.6, 1 |
| grade_submission | 2101.2 / 2308.4 / 2326.8, 3 |
| course_enrollments | 125.7 / 125.7 / 125.7, 1 |
| account_users | 184.3 / 188.4 / 188.7, 3 |
| discussion_topics_api | 551.0 / 551.0 / 551.0, 1 |

## First unexpected responses

- vus8-warmup: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-warmup: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-warmup: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-warmup: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-warmup: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-1: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-1: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-1: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-1: graphql_course_work: status 500 http://bench-server:3000/api/graphql
- vus8-1: graphql_course_work: status 500 http://bench-server:3000/api/graphql
