# frozen_string_literal: true
# Seeds canvas_test_<SLOT> with a deterministic world covering all sis-jobs endpoints,
# then prints JSON with tokens and ids for http_diff.py.

require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
root.update!(allow_sis_import: true)
site_admin = Account.site_admin

# Users + tokens
def make_user(name, _account, root_acc)
  u = User.create!(name:, workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\s+/, '_')}_#{u.id}@example.com", account: root_acc, workflow_state: "active")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root_acc, depth: 0)
  tok = u.access_tokens.create!(purpose: "http_diff")
  [u, tok.full_token]
end

site_admin_u, site_admin_tok = make_user("Site Admin", site_admin, root)
site_admin.account_users.create!(user: site_admin_u)
root.account_users.create!(user: site_admin_u)

# View-only site admin (has view_jobs, NOT manage_jobs)
view_role = Role.create!(name: "ViewJobsOnly_#{Time.now.to_i}", base_role_type: "AccountMembership", account: site_admin, workflow_state: "active")
RoleOverride.create!(context: site_admin, role: view_role, permission: "view_jobs", enabled: true)
RoleOverride.create!(context: site_admin, role: view_role, permission: "manage_jobs", enabled: false)
view_only_u, view_only_tok = make_user("View Only", site_admin, root)
site_admin.account_users.create!(user: view_only_u, role: view_role)

root_admin_u, root_admin_tok = make_user("Root Admin", root, root)
root.account_users.create!(user: root_admin_u)

outsider_u, outsider_tok = make_user("Outsider", root, root)

# Sub-account (non-root) and disabled root account
sub_acc = root.sub_accounts.create!(name: "Sub Account", root_account: root)
sub_acc.update!(sis_source_id: "sub_sis_1")
sub_acc.account_users.create!(user: root_admin_u)

disabled_root = Account.create!(name: "Disabled Root", allow_sis_import: false)
disabled_root.account_users.create!(user: root_admin_u)

# Courses & terms for sis_api and progress
now = Time.utc(2026, 11, 23, 20, 0, 0)
term_early = root.enrollment_terms.create!(name: "Early Term", start_at: now - 14.days, end_at: now - 7.days)
term_late = root.enrollment_terms.create!(name: "Late Term", start_at: now + 7.days, end_at: now + 14.days)

course_pub = Course.create!(name: "Pub Course", account: sub_acc, root_account: root, workflow_state: "available", sis_source_id: "c_sis_1", enrollment_term: term_early)
sec1 = course_pub.course_sections.create!(name: "Sec 1", sis_source_id: "s1", integration_id: "si1")
course_pub.course_sections.create!(name: "Deleted Sec", workflow_state: "deleted")

course_origin = Course.create!(name: "Origin Course", account: sub_acc, root_account: root, workflow_state: "available", sis_source_id: "c_orig")
course_pub.course_sections.create!(name: "Xlist Sec", nonxlist_course: course_origin, sis_source_id: "sx1")

course_late = Course.create!(name: "Late Course", account: sub_acc, root_account: root, workflow_state: "available", enrollment_term: term_late)
course_unpub = Course.create!(name: "Unpub Course", account: sub_acc, root_account: root, workflow_state: "created")

ag = course_pub.assignment_groups.create!(name: "Homework", group_weight: 50.0, sis_source_id: "ag1", integration_data: { "k" => "v" })

# Install post_grades tool on sub_acc
sub_acc.context_external_tools.create!(
  name: "Post Grades Tool",
  domain: "http://example.com/lti",
  consumer_key: "key",
  shared_secret: "secret",
  settings: { post_grades: { url: "http://example.com/lti/post_grades" } }
)

a1 = course_pub.assignments.create!(title: "A1", post_to_sis: true, assignment_group: ag, points_possible: 10.0, submission_types: "online_text_entry,online_url", integration_id: "int1", integration_data: { "x" => 1 })
a2 = course_pub.assignments.create!(title: "A2", post_to_sis: true, assignment_group: ag, omit_from_final_grade: true, due_at: now + 2.days)
a3 = course_pub.assignments.create!(title: "A3", post_to_sis: true, assignment_group: ag, grading_type: "not_graded")
course_pub.assignments.create!(title: "A_nopost", post_to_sis: false)
course_pub.assignments.create!(title: "A_unpub", post_to_sis: true, workflow_state: "unpublished")
course_late.assignments.create!(title: "A_late", post_to_sis: true)

ov_active = a2.assignment_overrides.create!(title: "Sec Override", set_type: "CourseSection", set_id: sec1.id, due_at: now + 3.days, due_at_overridden: true)
ov_del = a3.assignment_overrides.create!(title: "Deleted Override", set_type: "CourseSection", set_id: sec1.id, due_at: now + 4.days, due_at_overridden: true)
ov_del.destroy

# Progress records
p_acct = Progress.create!(context: root, user: root_admin_u, tag: "course_batch_update", completion: 55.0, message: "hello", workflow_state: "running")
p_done = Progress.create!(context: course_pub, user: root_admin_u, tag: "content_export", completion: 100.0, message: "done", workflow_state: "completed", results: { "id" => 42, "ok" => true })
p_queued_res = Progress.create!(context: root_admin_u, user: root_admin_u, tag: "user_task", completion: 0.0, workflow_state: "queued", results: { "hidden" => 1 })
cm = ContentMigration.create!(context: course_pub)
p_cm = Progress.create!(context: cm, user: root_admin_u, tag: "content_migration", workflow_state: "running")
cr = CourseReport.create!(course: course_pub, root_account: root, user: root_admin_u, report_type: "test")
p_cr = Progress.create!(context: cr, user: root_admin_u, tag: "course_report", workflow_state: "completed")

# SIS Batches & Errors & Rollback Data
sb_created = root.sis_batches.create!(workflow_state: "created", progress: 0, user: root_admin_u, data: { import_type: "instructure_csv" }, options: { skip_deletes: false, update_sis_id_if_login_claimed: false })
sb_importing = root.sis_batches.create!(workflow_state: "importing", progress: 40, user: root_admin_u, data: { import_type: "instructure_csv" }, started_at: now - 5.minutes)
sb_imported = root.sis_batches.create!(workflow_state: "imported", progress: 100, user: root_admin_u, data: { import_type: "instructure_csv", counts: { users: 2 } }, started_at: now - 10.minutes, ended_at: now - 8.minutes, diffing_data_set_identifier: "ds1", diffing_remaster: false, diffing_threshold_exceeded: false)
sb_expired = root.sis_batches.create!(workflow_state: "imported", progress: 100, data: { import_type: "instructure_csv" })
sb_expired.roll_back_data.create!(context: term_early, previous_workflow_state: "active", updated_workflow_state: "deleted", created_at: now - 31.days, updated_at: now - 31.days)
sb_restorable = root.sis_batches.create!(workflow_state: "imported", progress: 100, data: { import_type: "instructure_csv" })
sb_restorable.roll_back_data.create!(context: term_early, previous_workflow_state: "active", updated_workflow_state: "deleted", created_at: now - 1.day, updated_at: now - 1.day)

sb_with_atts = root.sis_batches.create!(workflow_state: "imported_with_messages", progress: 100, user: root_admin_u)
att_csv = Attachment.create!(filename: "users.csv", uploaded_data: StringIO.new("user_id\nu1\n"), context: sb_with_atts, root_account: root)
att_diff = Attachment.create!(filename: "diff.csv", uploaded_data: StringIO.new("user_id\nu2\n"), context: sb_with_atts, root_account: root)
att_err = Attachment.create!(filename: "errors.csv", uploaded_data: StringIO.new("err\n"), context: sb_with_atts, root_account: root)
sb_with_atts.update!(
  data: { import_type: "instructure_csv", downloadable_attachment_ids: [att_csv.id, att_diff.id], diffed_attachment_ids: [att_diff.id] },
  errors_attachment: att_err
)

p_sb = Progress.create!(context: sb_imported, user: root_admin_u, tag: "sis_batch_state_restore", workflow_state: "completed", completion: 100.0)

sb_imported.sis_batch_errors.create!(root_account: root, file: "users.csv", message: "warn 1", row: 1, failure: false, created_at: now - 3.minutes)
sb_imported.sis_batch_errors.create!(root_account: root, file: "users.csv", message: "fail 2", row: 2, failure: true, row_info: "bad,row", created_at: now - 2.minutes)
sb_created.sis_batch_errors.create!(root_account: root, file: "courses.csv", message: "warn 3", row: 5, failure: false, created_at: now - 1.minute)

# Delayed Jobs & Failed Jobs
j_q1 = Delayed::Job.create!(tag: "Kernel.pp", queue: "canvas_queue", run_at: now - 2.hours, priority: 10, max_attempts: 1, handler: "--- !ruby/struct:Test {}\n")
j_q2 = Delayed::Job.create!(tag: "Kernel.p", queue: "canvas_queue", run_at: now - 1.hour, priority: 10, max_attempts: 1, handler: "--- !ruby/struct:Test {}\n", shard_id: 101)
j_held = Delayed::Job.create!(tag: "Kernel.pp", queue: "canvas_queue", run_at: now - 1.day, locked_by: "on hold", locked_at: now - 1.day, attempts: 50, max_attempts: 1, handler: "--- !ruby/struct:Test {}\n")
j_run1 = Delayed::Job.create!(tag: "Kernel.puts", queue: "canvas_queue", run_at: now - 3.hours, locked_by: "worker1", locked_at: now - 2.hours, strand: "run_strand", max_attempts: 1, handler: "--- !ruby/struct:Test {}\n")
j_fut1 = Delayed::Job.create!(tag: "Kernel.future_a", queue: "canvas_queue", run_at: now + 2.hours, max_attempts: 1, handler: "--- !ruby/struct:Test {}\n")
j_fut2 = Delayed::Job.create!(tag: "Kernel.future_b", queue: "canvas_queue", run_at: now + 1.day, strand: "fut_strand", max_attempts: 1, handler: "--- !ruby/struct:Test {}\n")

# Strands & Singletons for unstuck / manage
j_s1 = Delayed::Job.create!(tag: "StrandJob", queue: "canvas_queue", run_at: now - 1.hour, strand: "stuck_strand", max_concurrent: 2, next_in_strand: false, max_attempts: 1, handler: "--- {}\n")
j_s2 = Delayed::Job.create!(tag: "StrandJob", queue: "canvas_queue", run_at: now - 30.minutes, strand: "stuck_strand", max_concurrent: 2, next_in_strand: false, max_attempts: 1, handler: "--- {}\n")
Delayed::Job.where(id: [j_s1.id, j_s2.id]).update_all(next_in_strand: false, max_concurrent: 2)

j_ok_s = Delayed::Job.create!(tag: "StrandJob", queue: "canvas_queue", run_at: now - 1.hour, strand: "ok_strand", max_concurrent: 1, max_attempts: 1, handler: "--- {}\n")
j_blk_s = Delayed::Job.create!(tag: "StrandJob", queue: "canvas_queue", run_at: now - 1.hour, strand: "blocked_strand", source: "JobsMigrator::StrandBlocker", next_in_strand: false, max_attempts: 1, handler: "--- {}\n")

j_sing1 = Delayed::Job.create!(tag: "SingJob", queue: "canvas_queue", run_at: now - 2.hours, singleton: "stuck_sing", max_attempts: 1, handler: "--- {}\n")
Delayed::Job.where(id: j_sing1.id).update_all(next_in_strand: false)
j_sing2 = Delayed::Job.create!(tag: "SingJob", queue: "canvas_queue", run_at: now - 1.hour, singleton: "ok_sing", max_attempts: 1, handler: "--- {}\n")
j_sing_blk = Delayed::Job.create!(tag: "SingJob", queue: "canvas_queue", run_at: now - 1.hour, singleton: "blocked_sing", source: "JobsMigrator::StrandBlocker", locked_by: "blocker job", next_in_strand: false, max_attempts: 1, handler: "--- {}\n")

# Throttle targets
2.times { Delayed::Job.create!(tag: "Throttle.a", queue: "canvas_queue", run_at: now - 10.minutes, shard_id: 101, max_attempts: 1, handler: "--- {}\n") }
Delayed::Job.create!(tag: "Throttle.b", queue: "canvas_queue", run_at: now - 10.minutes, shard_id: 102, max_attempts: 1, handler: "--- {}\n")

# Failed jobs (with valid Delayed::PerformableMethod handlers so requeue! succeeds in Rails)
fail_handler_1 = Delayed::PerformableMethod.new(Kernel, :raise, args: ["boom 1"]).to_yaml
fail_handler_2 = Delayed::PerformableMethod.new(Kernel, :raise, args: ["boom 2"]).to_yaml
fj1 = Delayed::Job::Failed.create!(tag: "Kernel.raise", queue: "canvas_queue", run_at: now - 1.day, failed_at: now - 1.day, original_job_id: 88801, attempts: 1, max_attempts: 1, handler: fail_handler_1, last_error: "boom 1")
fj2 = Delayed::Job::Failed.create!(tag: "Kernel.raise", queue: "canvas_queue", run_at: now - 1.hour, failed_at: now - 1.hour, original_job_id: 88802, attempts: 1, max_attempts: 1, handler: fail_handler_2, last_error: "boom 2")

out = {
  now: now.iso8601,
  site_admin_tok:,
  view_only_tok:,
  root_admin_tok:,
  outsider_tok:,
  root_id: root.id,
  sub_acc_id: sub_acc.id,
  disabled_root_id: disabled_root.id,
  course_pub_id: course_pub.id,
  course_unpub_id: course_unpub.id,
  p_acct_id: p_acct.id,
  p_done_id: p_done.id,
  p_queued_res_id: p_queued_res.id,
  p_cm_id: p_cm.id,
  p_cr_id: p_cr.id,
  p_sb_id: p_sb.id,
  sb_created_id: sb_created.id,
  sb_importing_id: sb_importing.id,
  sb_imported_id: sb_imported.id,
  sb_expired_id: sb_expired.id,
  sb_restorable_id: sb_restorable.id,
  sb_with_atts_id: sb_with_atts.id,
  j_q1_id: j_q1.id,
  j_q2_id: j_q2.id,
  j_held_id: j_held.id,
  j_run1_id: j_run1.id,
  j_fut1_id: j_fut1.id,
  j_ok_s_id: j_ok_s.id,
  fj1_id: fj1.id,
  fj2_id: fj2.id,
  fj2_orig_id: fj2.original_job_id
}
puts JSON.generate(out)
