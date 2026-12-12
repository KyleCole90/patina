# Wave 23 users and profile

At coordinator cutoff, only this report is landing. No implementation SHA.
From `d6b92e350f3` to cutoff, users/profile `Fallback(` stays 168 → 168.
No unregistered area rows. cp22 check-suite proxies 0 → 0. Outside the
suite one unregistered course MP4 hit was addressed by `ad94d1215f1`
in another worker's commit. Three direct MP4 probes matched, including
anonymous access. No checkpoint rerun here.

The unlanded patch at `/scratch/wave23/users/w23-users.patch` applies
to `8ab457899a0` and would leave 35 sites. It includes remembered-login
cache headers, profiles and settings, signup, confirmations and messages,
observer links, merges and splits, user lists, page views and error pages.
Gate 1 build 4 matched 555/561 full HTTP and DB cases with zero proxies.
Build 5 matched all six prior failures and 181/182 targeted cases in total.
The outstanding student-view self roster was missing the Grades link.
The patch includes the unbuilt STI fix in courses/roster_user.rs.
Rails ran 95 files, 2 failures in 2,822 examples (new_content_migrations
and registration_landing_page). Cutoff stopped the 81-file extension
and queued build. Rust gate 2, served counts and gate 4 remain undone.

Remaining dependencies include auth sessions, registry, SAML and LDAP
(auth), Switchman, ICU, reCAPTCHA and remote services (shell), grading
standards (grading), enrollment callbacks (courses), inbox replies and
conversation splits (calendar-dash), and dependent model merge callbacks.
All implementation work still needs landing after verification.

Slot 10, 05:09–15:24 UTC Dec 12. Scope 2,903 Ruby lines, 0 Rust lines landed.
