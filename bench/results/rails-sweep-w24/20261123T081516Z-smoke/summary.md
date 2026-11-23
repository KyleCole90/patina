# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rails-sweep-w24 20261123T081516Z-smoke

**Verdict: VALID**

Startup: 38.52 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 404 | 69.9 | 261.0 | 1368.4 | 1892.2 | 0 | 16.99 | 2.00 | 0.09 | 0.04 | 25 | 1071, 865 | 21039 | valid |
| vus32-1 | 2872 | 140.9 | 142.6 | 681.0 | 1075.6 | 0 | 19.77 | 1.64 | 0.15 | 0.07 | 25 | 1094, 1021 | 24405 | valid |
| vus128-warmup (warmup) | 1004 | 160.7 | 614.9 | 1446.0 | 2328.0 | 0 | 16.63 | 1.44 | 0.14 | 0.08 | 25 | 1100, 1038 | 24971 | valid |
| vus128-1 | 3778 | 174.5 | 625.4 | 1486.1 | 2149.5 | 0 | 18.37 | 1.59 | 0.16 | 0.10 | 25 | 1105, 1067 | 25466 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 140.9 [140.9-140.9] | 142.6 [142.6-142.6] | 681.0 [681.0-681.0] | 1075.6 [1075.6-1075.6] |
| 128 | 1 | 174.5 [174.5-174.5] | 625.4 [625.4-625.4] | 1486.1 [1486.1-1486.1] | 2149.5 [2149.5-2149.5] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 26.0 / 430.1 / 760.8, 545 | 497.3 / 1374.8 / 1978.5, 714 |
| graphql_course_work | 172.5 / 592.3 / 750.4, 528 | 663.6 / 1504.2 / 2120.0, 722 |
| conversations_unread | 30.6 / 485.9 / 695.1, 436 | 498.3 / 1209.5 / 1579.4, 629 |
| content_shares_unread | 35.0 / 380.2 / 600.2, 392 | 550.5 / 1358.2 / 1937.4, 449 |
| planner_items | 213.4 / 632.4 / 905.2, 190 | 619.4 / 1412.2 / 1812.1, 212 |
| calendar_events | 522.0 / 1091.0 / 1636.6, 147 | 898.3 / 1934.2 / 2354.8, 192 |
| course_sections | 46.1 / 416.9 / 594.4, 90 | 631.4 / 1714.4 / 2523.1, 106 |
| assignment_groups | 539.7 / 792.1 / 1156.5, 70 | 972.8 / 1828.8 / 2066.7, 105 |
| course_users | 447.5 / 998.5 / 1294.6, 74 | 745.9 / 1400.1 / 1782.8, 93 |
| gradebook | 341.0 / 787.8 / 1083.8, 64 | 618.4 / 1731.9 / 2113.2, 83 |
| modules_page | 558.4 / 978.5 / 1670.6, 60 | 762.1 / 1443.0 / 2460.6, 73 |
| gradebook_submissions | 566.3 / 1023.6 / 1172.5, 46 | 1016.8 / 1985.1 / 2586.5, 58 |
| dashboard | 258.3 / 529.4 / 703.2, 43 | 736.5 / 1514.7 / 1916.1, 43 |
| dashboard_cards | 116.6 / 250.8 / 307.6, 30 | 529.0 / 1747.0 / 2321.5, 46 |
| course_home | 585.6 / 1228.1 / 1894.4, 35 | 838.3 / 2332.7 / 2470.3, 47 |
| assignment_page | 604.7 / 1040.3 / 1056.6, 20 | 760.0 / 1733.7 / 1892.6, 39 |
| discussion_page | 459.6 / 1175.5 / 1207.9, 25 | 751.2 / 1497.2 / 2381.6, 37 |
| modules_api | 349.2 / 768.1 / 1036.9, 18 | 716.7 / 1408.8 / 1454.9, 30 |
| pages_api | 142.6 / 464.5 / 496.1, 20 | 560.2 / 1561.3 / 2031.6, 18 |
| create_discussion_entry | 281.2 / 434.8 / 475.9, 10 | 591.2 / 1260.0 / 1979.4, 23 |
| assignments_index | 273.7 / 580.8 / 641.5, 8 | 760.1 / 1511.5 / 2190.9, 18 |
| grade_submission | 477.3 / 620.1 / 623.6, 8 | 701.3 / 1911.7 / 2390.0, 18 |
| course_enrollments | 581.9 / 1070.8 / 1083.0, 5 | 976.7 / 1769.3 / 2019.5, 8 |
| account_users | 322.1 / 392.7 / 393.4, 6 | 624.7 / 1435.0 / 1615.7, 9 |
| discussion_topics_api | 277.6 / 311.0 / 313.9, 2 | 906.1 / 1275.1 / 1351.5, 6 |
