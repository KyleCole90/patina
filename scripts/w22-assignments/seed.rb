# frozen_string_literal: true

# Gate 1 seed for w22 assignments. Request clock: 2026-05-04 12:00 UTC.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, locale = nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
%w[teach stu stu2 other ta].each do |k|
  u, p = make_user(root, k.tr("_", " "))
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
%w[teach_es stu_es].each do |k|
  u, p = make_user(root, k.tr("_", " "), "es")
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end

# --- L. locale pages
lc = root.courses.create!(name: "Locale Course", workflow_state: "available")
[users["teach"], users["teach_es"]].each { |t| lc.enroll_teacher(t, enrollment_state: "active") }
[users["stu"], users["stu_es"], users["stu2"]].each { |s| lc.enroll_student(s, enrollment_state: "active") }
sec2 = lc.course_sections.create!(name: "Sec Two")
l_plain = lc.assignments.create!(title: "Plain", submission_types: "online_text_entry,online_upload", points_possible: 10, workflow_state: "published", description: "<p>Hola</p>")
l_dates = lc.assignments.create!(title: "Dated", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                 due_at: Time.utc(2026, 5, 10, 18), unlock_at: Time.utc(2026, 5, 1), lock_at: Time.utc(2026, 5, 20))
ov = l_dates.assignment_overrides.create!(set: sec2, due_at: Time.utc(2026, 5, 12, 18), due_at_overridden: true)
l_sub = lc.assignments.create!(title: "Submitted", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
l_sub.submit_homework(users["stu"], submission_type: "online_text_entry", body: "one")
l_sub.submit_homework(users["stu"], submission_type: "online_text_entry", body: "two")
l_sub.submit_homework(users["stu_es"], submission_type: "online_text_entry", body: "uno")
rubric = lc.rubrics.create!(title: "Rub", data: [{ points: 5, description: "Crit", long_description: "", id: "c1", ratings: [{ points: 5, description: "Full", id: "r1" }, { points: 0, description: "None", id: "r2" }] }], user: users["teach"])
l_rub = lc.assignments.create!(title: "Rubric Asg", submission_types: "online_text_entry", points_possible: 5, workflow_state: "published")
rubric.associate_with(l_rub, lc, purpose: "grading", use_for_grading: true)
tool = lc.context_external_tools.create!(name: "Tool", url: "http://tool.example.com/launch", consumer_key: "k", shared_secret: "s")
l_tool = lc.assignments.create!(title: "Tool Asg", submission_types: "external_tool", points_possible: 10, workflow_state: "published",
                                external_tool_tag_attributes: { url: "http://tool.example.com/launch", new_tab: false })
out.merge!(lc: lc.id, l_plain: l_plain.id, l_dates: l_dates.id, l_sub: l_sub.id, l_rub: l_rub.id, l_tool: l_tool.id, l_tool_id: tool.id)

lc2 = root.courses.create!(name: "Locale A2", workflow_state: "available")
lc2.enable_feature!(:assignments_2_student)
lc2.enable_feature!(:assignments_2_teacher) rescue nil
[users["teach"], users["teach_es"]].each { |t| lc2.enroll_teacher(t, enrollment_state: "active") }
[users["stu"], users["stu_es"]].each { |s| lc2.enroll_student(s, enrollment_state: "active") }
l2_plain = lc2.assignments.create!(title: "A2 Plain", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
out.merge!(lc2: lc2.id, l2_plain: l2_plain.id)

admin, admin_p = make_user(root, "admin")
root.account_users.create!(user: admin)
out.merge!(admin: admin.id, admin_p: admin_p.id)

# --- S. due date cache (SLM): anonymous / moderated, late policy
sc = root.courses.create!(name: "SLM Course", workflow_state: "available")
sc.enroll_teacher(users["teach"], enrollment_state: "active")
[users["stu"], users["stu2"]].each { |st| sc.enroll_student(st, enrollment_state: "active") }
s_anon = sc.assignments.create!(title: "Anon", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                anonymous_grading: true, due_at: Time.utc(2026, 5, 10, 18))
s_mod = sc.assignments.create!(title: "Mod", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                               moderated_grading: true, grader_count: 1, final_grader: users["teach"], due_at: Time.utc(2026, 5, 10, 18))
s_plain = sc.assignments.create!(title: "SPlain", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                 due_at: Time.utc(2026, 5, 10, 18))
s_ov = s_anon.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.utc(2026, 5, 11, 18), due_at_overridden: true, title: "1 student")
s_ov.assignment_override_students.create!(user: users["stu2"])
dc = root.courses.create!(name: "Dup Course", workflow_state: "available")
dc.enroll_teacher(users["teach"], enrollment_state: "active")
d_plain = dc.assignments.create!(title: "DPlain", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                 due_at: Time.utc(2026, 5, 10, 18))
out.merge!(dc: dc.id, d_plain: d_plain.id)
out.merge!(sc: sc.id, s_anon: s_anon.id, s_mod: s_mod.id, s_plain: s_plain.id, s_ov: s_ov.id)

lp = root.courses.create!(name: "Late Course", workflow_state: "available")
lp.enroll_teacher(users["teach"], enrollment_state: "active")
lp.enroll_student(users["stu"], enrollment_state: "active")
lp.create_late_policy!(missing_submission_deduction_enabled: true, missing_submission_deduction: 50,
                       late_submission_deduction_enabled: true, late_submission_deduction: 10, late_submission_interval: "day")
lp_a = lp.assignments.create!(title: "Late Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                              due_at: Time.utc(2026, 6, 10, 18))
out.merge!(lp: lp.id, lp_a: lp_a.id)

# --- G. grading periods: closed (Jan-Mar, closed Apr 1) and open (Apr-Jun)
gc = root.courses.create!(name: "GP Course", workflow_state: "available")
gc.enroll_teacher(users["teach"], enrollment_state: "active")
gc.enroll_student(users["stu"], enrollment_state: "active")
gpg = root.grading_period_groups.create!(title: "Year")
gpg.enrollment_terms << gc.enrollment_term
gp_closed = gpg.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 31, 23, 59), close_date: Time.utc(2026, 4, 1))
gp_open = gpg.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 4, 1), end_date: Time.utc(2026, 6, 30, 23, 59), close_date: Time.utc(2026, 7, 1))
g_closed = gc.assignments.create!(title: "Closed Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                  due_at: Time.utc(2026, 3, 15, 18), description: "<p>d</p>")
g_open = gc.assignments.create!(title: "Open Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                due_at: Time.utc(2026, 5, 20, 18))
# graded directly: the seed's real clock is past both close dates
{ g_closed => 8, g_open => 7 }.each do |a, sc|
  a.submissions.find_by!(user: users["stu"]).update_columns(score: sc, grade: sc.to_s, workflow_state: "graded",
                                                             graded_at: Time.utc(2026, 4, 2), grader_id: users["teach"].id)
end
out.merge!(gc: gc.id, g_closed: g_closed.id, g_open: g_open.id, gp_closed: gp_closed.id, gp_open: gp_open.id)

# --- N. override broadcasts (SEED_NOTIFY=1): assignments older than 3 hours at the request clock
if ENV["SEED_NOTIFY"] == "1"
  Notification.create!(name: "Assignment Due Date Changed", category: "Due Date")
  Notification.create!(name: "Assignment Due Date Override Changed", category: "Due Date")
  Notification.create!(name: "Assignment Changed", category: "Course Content")
  Notification.create!(name: "Assignment Created", category: "Due Date")
end
nc = root.courses.create!(name: "Notify Course", workflow_state: "available")
nsec = nc.course_sections.create!(name: "N Sec")
nc.enroll_teacher(users["teach"], enrollment_state: "active")
nc.enroll_teacher(users["teach_es"], enrollment_state: "active")
nc.enroll_ta(users["ta"], enrollment_state: "active", section: nsec, limit_privileges_to_course_section: true)
nc.enroll_student(users["stu"], enrollment_state: "active")
nc.enroll_student(users["stu2"], enrollment_state: "active", section: nsec)
nc.enroll_student(users["stu_es"], enrollment_state: "active", section: nsec)
n_a = nc.assignments.create!(title: "Notify Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                             due_at: Time.utc(2026, 5, 10, 18))
n_unpub = nc.assignments.create!(title: "Notify Unpub", submission_types: "online_text_entry", points_possible: 10, workflow_state: "unpublished",
                                 due_at: Time.utc(2026, 5, 10, 18))
n_ov = n_a.assignment_overrides.create!(set: nsec, due_at: Time.utc(2026, 5, 12, 18), due_at_overridden: true)
# a lock-only override doesn't exclude nstu3 from the assignment's due date broadcast
n_lock = n_a.assignment_overrides.create!(lock_at: Time.utc(2026, 5, 30, 18), lock_at_overridden: true)
n_stu3, = make_user(root, "nstu3")
nc.enroll_student(n_stu3, enrollment_state: "active")
n_lock.assignment_override_students.create!(user: n_stu3)
n_obs, = make_user(root, "nobs")
nc.enroll_user(n_obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: users["stu2"].id)
n_obs2, = make_user(root, "nobs2")
nc.enroll_user(n_obs2, "ObserverEnrollment", enrollment_state: "active", associated_user_id: n_stu3.id)
[n_a, n_unpub].each { |a| a.update_columns(created_at: Time.utc(2026, 4, 1)) }
CommunicationChannel.update_all(workflow_state: "active")
out.merge!(nc: nc.id, nsec: nsec.id, n_a: n_a.id, n_unpub: n_unpub.id, n_ov: n_ov.id)

puts out.to_json
