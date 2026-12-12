# Wave 23 LTI registrations and services

Slot 2, base `d6b92e350f3`. The 14 area files from wave 22 had
131 literal `Fallback(` occurrences and now have 0, including the
two dispatcher matches. Both cp22 samples had 0 area proxy hits.
The rerun and HTTP probes had 0 area proxy hits. No unregistered
area routes were found. There were 15 unchanged occurrences in
other files touched for shared helpers and callers.

## Changes

- `d6b7262ca80` preserves the incoming log session cookie,
  error metadata before action dispatch, Ruby URI validation
  errors, signing configuration and binary cache values. It also
  supports timed service requests with headers.
- `64eecbd0099` handles template binding and local copies, bulk and
  single control writes, deployment defaults, history snapshots,
  registration validation, dynamic overlays, LTI 2 registrations,
  IMS object conversion and validation, Live Events subscriptions,
  plagiarism assignment overrides and transactional proxy updates.
- Used `073b043b6fa` for nested YAML flow collections and
  `899d7204f11` for URI references after equivalent helpers landed.

## Verification

- All 528 HTTP and full database comparisons matched on Rails and
  Rust, with Rust serving all 528 according to served.py. The
  lti-reg-writes runner includes logged-out and denied requests.
- Both modes passed 463 check-suite examples across 29 files.
  The same four additional cp22 examples outside the suite failed
  on both servers. Three in apps_page_spec expected Manage or
  Discover instead of Monitor. One in platform_notification_service_spec
  could not find the notification button.
- 15 focused tests passed, including the route table. The write
  safety scan reported only the three existing bookmarks findings.
- Gate 4 changed the invalid-secret response to "Invalid Tool Proxy
  mutant". The probe caught that exact difference (0/1). The real
  binary matched. After the first revert build failed, the saved
  mutant was tested directly. The repeat build was stopped on the
  coordinator's wrap-up request.

## Left

No literal area sites remain. The full passing runs preceded the
last shared-file merges. These included switching to the equivalent
upstream URI and YAML helpers and retaining the shared
deployment callbacks from `27bb3163227`. The combined tree did not get another
full parity run before wrap-up. The test environment uses a null
registration cache and has no Live Events service. Successful
remote subscription, cached install and positive external
acknowledgement were not tested end to end. Invalid payloads,
unconfigured subscriptions and rollback were exercised locally.
