# Course and content job producers at 436e786701f

Paths start in app/models unless shown otherwise. N denotes n_strand,
S strand and U singleton. Root and course refer to global IDs unless
specified. A dash means no explicit key. The test column counts queued
jobs. Production-only sends run inline in test (config/initializers/delayed_job.rb:225),
including the explicit synchronous option at course.rb:579. The cp26
HTTP and spec logs do not count inserts, so ? means unmeasured.

| Site | Receiver and method | Key | Test |
|---|---|---|---|
| course.rb:579 | Course#update_account_associations | — | 0 |
| course.rb:609 | EnrollmentState.invalidate_states_for_course_or_section | N invalidate_enrollment_states/root | 0 |
| course.rb:617 | EnrollmentState.invalidate_access_for_course | N invalidate_access_for_course/root | 0 |
| course.rb:650 | CoursePacing::RemoveOverridesService.call | N course_pacing_remove_overrides/root | 0 |
| course.rb:855 | Course#remap_enrollment_roles | — | 0 |
| course.rb:1583 | EnrollmentState.process_states_for_ids | — | 0 |
| course.rb:1599 | User.update_account_associations | — | 0 |
| course.rb:1719 | Course#ingest_horizon_content | N horizon_content_discovery/root, U horizon_content_discovery:course | ? |
| course.rb:1758 | Course#recompute_student_scores_without_send_later | U recompute_student_scores:course for defaults, append :period for period-wide recompute, otherwise none | 0 |
| course.rb:1887 | Course#invite_uninvited_students | — | 0 |
| course.rb:1981 | User.update_account_associations | — | 0 |
| course.rb:2617 | Course#send_final_grades_to_endpoint | N send_final_grades_to_endpoint/root | 0 |
| course.rb:2619 | Course#expire_pending_grade_publishing_statuses | — | ? |
| course.rb:2764 | Course#bulk_assign_enrollment_paces | — | ? |
| course.rb:2798 | Course#generate_csv | — | ? |
| course.rb:4526 | Course.do_batch_update | — | ? |
| course.rb:4593 | Course#clear_todo_list_cache | U course_clear_cache_{course}_{association}, loose | ? |
| course_section.rb:84 | CourseSection#delete_enrollments_if_deleted | — | 0 |
| course_section.rb:202 | Course.update_account_associations | N update_account_associations/root | 0 |
| course_section.rb:299 | CourseSection.carry_over_course_favorites | — | 0 |
| course_section.rb:300 | Enrollment.batch_add_to_favorites | — | 0 |
| course_section.rb:308 | EnrollmentState.invalidate_states_for_course_or_section | N invalidate_enrollment_states/root | 0 |
| course_section.rb:310 | User.update_account_associations | — | 0 |
| course_section.rb:312 | Course#update_account_associations | — | 0 |
| course_section.rb:325 | CourseSection#ensure_enrollments_in_correct_section | — | 0 |
| course_section.rb:398 | CourseSection#remove_from_gradebook_filters | S RemoveSectionFromGradebookFilters:course | 0 |
| course_section.rb:440 | EnrollmentState.invalidate_states_for_course_or_section | N invalidate_enrollment_states/root | 0 |
| enrollment_state.rb:293 | EnrollmentState.process_states_for_ids | N caller strand if set | 0 |
| enrollment_state.rb:314 | EnrollmentState.process_term_states_in_ranges | N invalidate_states_for_term/root | 0 |
| enrollment_state.rb:341 | EnrollmentState.process_account_states_in_ranges | N invalidate_access_for_accounts/shard | 0 |
| content_export.rb:172 | ContentExport#export (handle_asynchronously) | — | ? |
| content_migration.rb:431 | ContentMigration#import_content | migration key | ? |
| content_migration.rb:439 | plugin worker#perform after commit | migration key | ? |
| content_migration.rb:480 | ContentMigration#queue_migration | — | ? |
| lib/canvas/migration/worker/course_copy_worker.rb:127 | CourseCopyWorker#perform | S migration.strand | ? |
| lib/canvas/migration/worker/zip_file_worker.rb:76 | ZipFileWorker#perform | S migration.strand | ? |
| lib/cc/importer/cc_worker.rb:98 | CCWorker#perform | S migration.strand | ? |
| gems/plugins/qti_exporter/lib/canvas/migration/worker/qti_worker.rb:79 | QtiWorker#perform | — | ? |
| app/controllers/courses_controller.rb:1040 | Course#sync_homeroom_enrollments | — | ? |
| app/controllers/courses_controller.rb:1941 | Course#touch_content_if_public_visibility_changed | — | 0 |
| app/controllers/courses_controller.rb:2024 | Course#re_send_invitations! | U course:re_send_invitations!:course | ? |
| app/controllers/courses_controller.rb:3641 | Course#touch_content_if_public_visibility_changed | — | 0 |
| app/controllers/courses_controller.rb:3655 | Course#sync_homeroom_enrollments | — | ? |
| app/controllers/courses_controller.rb:4768 | ConditionalRelease::Service.release_mastery_paths_content_in_course | N conditional_release_unassignment/root | 0 |
| app/controllers/course_reports_controller.rb:133 | CourseReport#run_report | S course_report:local_course_id | ? |
| app/controllers/horizon_controller.rb:56 | Courses::HorizonService.convert_course_to_horizon | — | ? |
| app/controllers/eportfolios_controller.rb:240 | ContentZipper.process_attachment | — | ? |

The migration key is S migration.strand when supplied, otherwise N
migrations:import_content/{master_course or initiated_source}_{root or global}.
The periodic initializer also schedules Course.sync_with_homeroom daily.
