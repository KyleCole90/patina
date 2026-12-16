# Wave 27 user lifecycle

Four direct `Fallback(` sites became zero in the shared user merge route and the users area merge, deletion and custom data routes.

## Changes

- `edb5fd5ac1f` shares enrollment transitions, Teams job construction, SMTP delivery, discussion recipients and submission comment helpers. The original callers retain their defaults.
- `70ec91cbf9f` moves or combines conversation participants and private threads, records ownership changes, handles enrollment conflicts and restores work on split. A participant delete refreshes the stream using the cached conversation and users, with the current count and message links. User deletion uses the enrollment and group callbacks and schedules Teams partial syncs. This commit also adds the reply lookup and staging queries in the shared user rows module.
- The same commit handles signed notification replies as the original recipient, including conversation messages, topic posts, entry replies, submission comments, and bounce delivery.

## Verification

Slot 3 evidence and reproducible fixtures are in `/scratch/wave27/user-lifecycle`.

- The gate build passed. All 30 requests were served directly, including four merge requests used to set up split cases. The 26 comparisons cover student and teacher deletion, admin, unauthorized and logged-out access, shared and private conversation collisions, conflicting enrollments, graded submissions, groups, account roles, overrides, observation, portfolios, appointments, moderation, Teams and signed mail.
- Each case compared status, content type, location, body and public database rows against two Rails runs. The SMTP refusal cases returned the Rails HTML 500 and staged the retry. HTML comparison trims blank lines and indentation. Row comparison ignores fields varying across Rails runs, runtime backtraces, audit hostnames and the order of the participant ID list from an unordered pluck. See `v4.log`, `check_final.py` and the empty `v4.diff`.
- The check-suite examples in `spec/apis/v1/users_api_spec.rb` and `spec/selenium/people/users_spec.rb` passed in external and Rust modes, 274 and 15 respectively. Rust logged 420 direct responses and zero proxies in the last run.
- Gate 4 disabled the user deletion callbacks. The API still returned success and the comparison detected the surviving enrollment rows. The patch was reverted and the clean binary rebuilt. The write safety checker reported zero fallbacks after a write.

## Coverage limits

The fixtures use one shard and a refused local SMTP connection. They do not establish successful remote delivery, custom provider behavior, or the contents of every localized mail template. The Teams cases check the queued job and database changes, not execution against Microsoft. Enrollment and group callbacks use the existing Rust transaction boundaries, so a failure partway through a later callback can leave earlier changes committed. The handler does not replay these writes through Rails.
