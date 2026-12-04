# w17 params-a: validations and complex params

Slot 13. Base `cb7cd1dea78`. Pattern from the brief: 187 `Fallback(` sites at
the base, 163 after. Over the commits below, 40 `Fallback(` lines went and 13
narrower ones came in (net -27).

## What changed

| commit | area | ported |
|---|---|---|
| `364ccdb768a` | shared | `api::error::record_errors`: `render json: record.errors` |
| `2208f7e87d8` | group categories | name, group_limit, self_signup and tag-limit errors on create, update and clone_with_name (model order); the NoMethodError 500 for a category without a context (API paths); import keeps a form body as params; a no-op update keeps `updated_at`; clone's XHR answer has no cache_buster |
| `060b93725cb` | grading periods | presence, date order, close date and overlap errors on update and batch_update |
| `dd497812a06` | courses | non-en locale updates with `validates_locale`; audit changes in permit-list order; cache_buster on web courses#update |
| `277b4dba9b1` | assignments | sis_assignment_id and integration_id on API create and update (manage_sis) |
| `57245e04432` | assignments | quiz publish and unpublish 401 page; require_user before require_context for JSON |
| `ee576e245fd` | user content | brand mobile CSS/JS for token requests; calendar no longer skips the rewrite for plain text outside a session |
| `541683f5ba4` | eportfolios | image and file sections; category and entry pages require a user |
| `f8f9b04df30` | scripts | `rust/scripts/params-a` gate 1 harness |

## Gates

- Gate 1 (`rust/scripts/params-a`, release build): assignment sis 44/44, quiz publish 10/10, brand overrides 12/12, course locale 30/30, grading periods 26/27, group categories 96/101, eportfolios 7/12.
  - Grading periods: Rails runs `recompute_student_scores` inline outside production (`delay_if_production`); Rust enqueues it as production does. HEAD did the same for date changes.
  - Group categories: 4 web 500s for a category without a context still go to Rails (an XHR 500 writes `session[:last_error_id]`); their ErrorReport differs only by the proxy's X-Forwarded-For. Clone writes a hex group uuid where Rails writes `CanvasSlug.generate_securish_uuid`: `groups_collab::generate_uuid` has 42 callers in 23 files, so I left it.
  - Eportfolios: the 5 remaining pages differ only in whitespace at tag edges, from whitespace HEAD's page template already had (wizard text, structure list, section headers); with that whitespace ignored, all 12 match.
- Gate 2 (check-suite ids of the 57 spec files whose requests reach these actions, external and rust, release build): 2455 examples each; external 2 failures, rust 1. `calendar2_month_spec.rb:388` fails in both modes; `course_settings_spec.rb:587` failed only with Rails alone.
- Gate 4 (dropped the grading period overlap error, own target dir and worktree): gate 1 goes to 23/27 (course update overlap, batch new overlaps existing, batch pair missing date). `grading_periods_api_spec` (5 check-suite examples) still passes: no check-suite request sends an overlap, which is why gate 1 covers it.
- `table_tests` pass; `write-safety/check.py` 0.

## Left, and why

- discussion_topic create complex params (attachments, graded and group topics): large features of their own.
- LTI complex params: lti-b's area. learning_object_dates time zone and notification sites: timeparse-b and notify-b.
- submissions#update web comment guards and assignment update linked objects: large features.
- assignment_groups web complex params, the other api_user_content file-link reasons, and the brand overrides on pages/json and submissions#create: need more plumbing than this wave had time for.
- Quiz publish logged out HTML: Rails' require_user redirect writes a warning flash and stored location, which the Call-based handler can't render.
- Grading period batch of several periods with a missing date; clone_with_name on an account category with self_signup; a taken assignment sis id.
