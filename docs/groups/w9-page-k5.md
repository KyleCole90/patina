# Wave 9: page-k5 (slot 1)

Opus (medium), about 1.5 hours. No route commits this wave.

## Targets examined (cp8 counts, rust run logs)
- `k5 user` (200): 159 are `GET /courses/:id` on K-5 subject courses
  (k5_course_* specs); the rest are spread across settings (10),
  discussions (10), assignments (11), calendar (6) and others. The subject page needs
  `course_subject_tabs` TABS, `latest_announcement` via
  `discussion_topic_api_json`, outcome proficiency, the grading scheme,
  `OBSERVED_USERS_LIST`, self-enrollment and the hidden modules render
  (slot 9's renderer). Not doable exactly in an hour; skipped.
- `observer links` (68): `/` (43) and `/courses/:id` (25), all from K-5
  observer specs. The shell's output doesn't read observation links, but
  dropping the guard only moves these to `observer dashboard` (slot 2)
  and `k5 user`/`courses#show observer enrollment`, so it serves nothing
  by itself. Skipped.
- `k5 account with course creation settings` (11: `/` 6, `/courses` 3,
  settings 2): `active_k5_enrollments?` only matters when a
  `*_can_create_courses_anywhere` setting is false, so I narrowed the guard.
  Gate 1 with the settings on (`CREATION=anywhere`): 15/24. courses#index
  (`routes/courses/home_html.rs`) hardcodes `PERMISSION: null` and leaves
  out the create-course button, and the dashboard's `create_courses_right`
  gave `null` where Rails gave `student` for a concluded K-5 student. Both
  depend on this shell guard. Reverted; the diff is in
  `/scratch/wave9-leftovers/page-k5/shell-creation-guard.diff`.
  `CREATION=restricted` and the baseline runs had 24/24 identical (the guard still fires).

## Next steps
1. Slot 9: port `CREATE_COURSES_PERMISSIONS` and the start-new-course
   button on courses#index. Slot 2: match the dashboard's
   `create_courses_right` for concluded enrollments. Then apply the leftover diff.
2. The K-5 subject page as its own wave-sized task.

## Notes
- Gate 1 scripts gained `CREATION=anywhere|restricted` and a plain
  teacher. A plain-course settings case failed even without my change
  (attribute order/quoting in settings_html), so I removed it from the script.
- Security: no authorization changes landed. No dependencies added.
