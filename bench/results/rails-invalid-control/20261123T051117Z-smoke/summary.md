# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rails-invalid-control 20261123T051117Z-smoke

**Verdict: INVALID** (vus8-warmup: 6 unexpected responses; vus8-1: 31 unexpected responses; probe: FAIL (4 problems in 75 requests))

Startup: 46.22 s from container start to the first good `release_notes_unread` response.
Probe: FAIL (4 problems in 75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 135 | 24.5 | 152.9 | 1130.0 | 1426.7 | 6 | 6.06 | 0.61 | 0.05 | 0.02 | 25 | 1002, 770 | 19483 | INVALID |
| vus8-1 | 891 | 42.7 | 49.1 | 621.7 | 1071.0 | 31 | 6.63 | 0.67 | 0.07 | 0.03 | 25 | 1052, 859 | 20848 | INVALID |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 42.7 [42.7-42.7] | 49.1 [49.1-49.1] | 621.7 [621.7-621.7] | 1071.0 [1071.0-1071.0] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 23.1 / 46.7 / 152.2, 161 |
| graphql_course_work | 154.3 / 375.5 / 515.5, 173 |
| conversations_unread | 22.8 / 43.8 / 77.7, 156 |
| content_shares_unread | 29.4 / 61.4 / 119.0, 113 |
| planner_items | 240.2 / 529.9 / 1151.2, 55 |
| calendar_events | 507.1 / 1015.1 / 1232.8, 47 |
| course_sections | 23.9 / 50.4 / 65.5, 31 |
| assignment_groups | 561.1 / 1094.7 / 1202.1, 30 |
| course_users | 410.6 / 811.7 / 832.6, 17 |
| gradebook | 374.0 / 566.8 / 588.5, 15 |
| modules_page | 591.6 / 1091.4 / 1432.4, 20 |
| gradebook_submissions | 468.0 / 1068.4 / 1100.3, 14 |
| dashboard | 182.1 / 389.4 / 403.6, 14 |
| dashboard_cards | 119.6 / 207.7 / 229.9, 6 |
| course_home | 654.8 / 870.3 / 873.6, 6 |
| assignment_page | 653.7 / 1032.4 / 1035.3, 6 |
| discussion_page | 463.6 / 842.2 / 933.8, 7 |
| modules_api | 312.4 / 373.4 / 384.9, 5 |
| pages_api | 130.4 / 274.2 / 293.9, 4 |
| create_discussion_entry | 210.0 / 369.2 / 385.5, 4 |
| assignments_index | 1204.7 / 1204.7 / 1204.7, 1 |
| grade_submission | 382.5 / 409.5 / 411.9, 2 |
| course_enrollments | 608.1 / 608.1 / 608.1, 1 |
| account_users | 236.2 / 254.5 / 256.1, 2 |
| discussion_topics_api | 207.8 / 207.8 / 207.8, 1 |

## First unexpected responses

- vus8-warmup: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-warmup: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-warmup: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-warmup: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-warmup: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-1: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-1: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-1: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-1: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
- vus8-1: course_sections: status 404 http://bench-server:3000/api/v1/courses/999999999/sections
