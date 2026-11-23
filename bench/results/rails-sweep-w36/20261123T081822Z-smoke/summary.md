# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rails-sweep-w36 20261123T081822Z-smoke

**Verdict: VALID**

Startup: 48.61 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 370 | 64.6 | 267.7 | 1588.9 | 2161.3 | 0 | 18.61 | 1.42 | 0.09 | 0.03 | 37 | 1014, 854 | 30697 | valid |
| vus32-1 | 2777 | 135.7 | 63.4 | 816.2 | 1257.7 | 0 | 20.97 | 1.55 | 0.13 | 0.06 | 37 | 1064, 983 | 34896 | valid |
| vus128-warmup (warmup) | 828 | 129.7 | 760.6 | 2121.5 | 2771.7 | 0 | 18.19 | 1.17 | 0.11 | 0.05 | 37 | 1074, 1001 | 35742 | valid |
| vus128-1 | 3190 | 149.2 | 699.2 | 1997.5 | 2823.2 | 0 | 19.43 | 1.48 | 0.13 | 0.09 | 37 | 1084, 1051 | 37613 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 135.7 [135.7-135.7] | 63.4 [63.4-63.4] | 816.2 [816.2-816.2] | 1257.7 [1257.7-1257.7] |
| 128 | 1 | 149.2 [149.2-149.2] | 699.2 [699.2-699.2] | 1997.5 [1997.5-1997.5] | 2823.2 [2823.2-2823.2] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 32.1 / 59.4 / 93.0, 517 | 481.9 / 1577.1 / 2569.6, 599 |
| graphql_course_work | 217.1 / 493.8 / 719.4, 483 | 721.1 / 1899.3 / 2693.3, 621 |
| conversations_unread | 32.0 / 57.6 / 99.3, 459 | 498.8 / 1645.3 / 2279.3, 517 |
| content_shares_unread | 40.9 / 73.8 / 119.6, 377 | 509.3 / 1630.6 / 2276.2, 381 |
| planner_items | 141.5 / 605.4 / 772.9, 185 | 616.2 / 1968.4 / 2727.1, 186 |
| calendar_events | 628.1 / 1191.9 / 1290.9, 144 | 1280.4 / 2578.8 / 3011.8, 152 |
| course_sections | 60.7 / 144.7 / 322.1, 91 | 581.0 / 1644.0 / 2439.1, 87 |
| assignment_groups | 784.9 / 1438.3 / 1776.8, 73 | 1147.5 / 2588.8 / 3275.5, 99 |
| course_users | 628.2 / 1203.4 / 1734.0, 73 | 1050.9 / 2741.2 / 3082.7, 68 |
| gradebook | 494.2 / 855.8 / 1130.4, 57 | 822.0 / 1941.8 / 2405.6, 70 |
| modules_page | 704.2 / 1674.1 / 1875.5, 58 | 975.8 / 2458.2 / 2899.2, 67 |
| gradebook_submissions | 702.1 / 1340.9 / 1892.4, 41 | 1406.2 / 2771.9 / 3778.9, 49 |
| dashboard | 272.3 / 482.0 / 594.6, 39 | 615.3 / 2293.6 / 2810.2, 40 |
| dashboard_cards | 154.1 / 290.3 / 390.2, 28 | 696.2 / 1573.3 / 1938.5, 38 |
| course_home | 816.1 / 1151.0 / 1535.8, 33 | 1009.6 / 1890.8 / 2167.3, 43 |
| assignment_page | 792.8 / 1823.8 / 2185.3, 18 | 1114.2 / 1971.5 / 3016.6, 35 |
| discussion_page | 630.5 / 1017.5 / 1561.2, 27 | 942.0 / 1792.0 / 1831.7, 25 |
| modules_api | 374.5 / 570.0 / 579.9, 15 | 955.9 / 1352.5 / 1563.8, 23 |
| pages_api | 189.9 / 341.8 / 463.5, 18 | 665.9 / 1580.7 / 2137.1, 12 |
| create_discussion_entry | 390.7 / 499.2 / 503.7, 14 | 660.6 / 1880.8 / 2153.2, 23 |
| assignments_index | 443.5 / 686.6 / 721.4, 9 | 844.1 / 1579.7 / 2272.0, 15 |
| grade_submission | 672.9 / 1228.8 / 1313.7, 6 | 1279.7 / 1762.0 / 1881.3, 17 |
| course_enrollments | 669.7 / 791.9 / 803.4, 4 | 1291.8 / 2223.6 / 2240.0, 8 |
| account_users | 258.2 / 572.8 / 608.1, 5 | 847.8 / 1293.8 / 1366.5, 10 |
| discussion_topics_api | 413.9 / 503.7 / 511.6, 3 | 701.2 / 1160.1 / 1183.3, 5 |
