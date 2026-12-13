# frozen_string_literal: true

# Gate 1 seed for wave 24 dashboard: api_find ids (SIS ids), planner notes,
# activity stream submission filters, recent feedback (media comments,
# restrict_quantitative_data, A2 links, markup in comments), a French
# dashboard (invitations, announcements, new course form) and a sidebar logo.
# W24_SET picks extras: kaltura, brand.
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
set = ENV["W24_SET"].to_s

root.settings[:teachers_can_create_courses] = true
root.save!
root.manually_created_courses_account

def make_user(acct, name, sis: nil, locale: nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123",
                           password_confirmation: "password123", sis_user_id: sis)
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm!
  u.preferences
  u.save!
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One", sis: "SIS-S1")
s2, s2_p = make_user(root, "Student Two")
obs, obs_p = make_user(root, "Observer One")
outsider, outsider_p = make_user(root, "Outsider")
fr, fr_p = make_user(root, "Francoise", locale: "fr")

c1 = Course.create!(name: "Biology", course_code: "BIO", account: root, workflow_state: "available", sis_source_id: "SIS-C1")
c2 = Course.create!(name: "Chemistry's Lab", course_code: "CHM", account: root, workflow_state: "available")
c3 = Course.create!(name: "Physique", course_code: "PHY", account: root, workflow_state: "available")
[c1, c2].each { |c| c.enroll_teacher(teacher, enrollment_state: "active") }
[c1, c2].each { |c| c.enroll_student(s1, enrollment_state: "active") }
c1.enroll_student(s2, enrollment_state: "active")
c1.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
c3.enroll_teacher(teacher, enrollment_state: "active")
c3.enroll_student(fr) # invited
c3.enroll_user(fr, "TeacherEnrollment") # invited
c2.enroll_student(fr, enrollment_state: "active")
g1 = c1.groups.create!(name: "Team", sis_source_id: "SIS-G1")
g1.add_user(s1, "accepted")

AccountNotification.create!(account: root, subject: "Bienvenue <b>a tous</b>", message: "<p>Salut</p>",
                            start_at: Time.utc(2026, 12, 1), end_at: Time.utc(2027, 1, 31), user: admin)

AccountNotification.create!(account: root, subject: "Files", start_at: Time.utc(2026, 12, 1), end_at: Time.utc(2027, 1, 31), user: admin,
                            message: %(<a href="/courses/#{c1.id}/files/5/download?wrap=1">f</a> <img src="/files/7/preview#x"> ) +
                                     %(<a href="https://x.example.com/files/9">x</a> <iframe src="/media_attachments_iframe/3?type=video"></iframe>))

# recent feedback for s1
c2.restrict_quantitative_data = true
c2.save!
root.enable_feature!(:restrict_quantitative_data)
c1.enable_feature!(:assignments_2_student)
a_plain = c1.assignments.create!(title: "Essay's draft", workflow_state: "published", submission_types: "online_text_entry", points_possible: 10)
a_quiz = c1.assignments.create!(title: "Quiz A2", workflow_state: "published", submission_types: "online_quiz", points_possible: 5)
a_rqd = c2.assignments.create!(title: "Lab report", workflow_state: "published", submission_types: "online_text_entry", points_possible: 20)
a_rqd_lg = c2.assignments.create!(title: "Lab letter", workflow_state: "published", submission_types: "online_text_entry",
                                  points_possible: 20, grading_type: "letter_grade")
a_media = c2.assignments.create!(title: "Talk", workflow_state: "published", submission_types: "online_text_entry", points_possible: 3)
[[a_plain, 7, "<p>Good &amp; <b>solid</b> work &#9731; with a really long tail " + ("lorem ipsum " * 12) + "</p>"],
 [a_quiz, 4, "fine"],
 [a_rqd, 13, "It's ok"],
 [a_rqd_lg, 18, nil],
 [a_media, 2, nil]].each do |a, score, comment|
  a.submit_homework(s1, body: "work") unless a == a_quiz
  a.grade_student(s1, score:, grader: teacher)
  a.submission_for_student(s1).add_comment(author: teacher, comment:) if comment
end
a_media.submission_for_student(s1).add_comment(author: teacher, comment: "", media_comment_id: "m-a#b_1", media_comment_type: "video")

if set == "kaltura"
  PluginSetting.create!(name: "kaltura", settings: { "partner_id" => "1234", "subpartner_id" => "123400", "domain" => "kaltura.example.com",
                                                     "resource_domain" => "cdn.kaltura.example.com", "rtmp_domain" => "rtmp.example.com" })
end
if set == "brand"
  bc = BrandConfig.create!(variables: { "ic-brand-right-sidebar-logo" => "https://example.com/logo.png" })
  root.update!(brand_config_md5: bc.md5)
end

# activity stream: a submission comment stream item for s1
topic = c1.discussion_topics.create!(title: "Week 1", message: "hello", user: teacher)
StreamItem.generate_all(topic, [s1.id, s2.id])

# an ungraded quiz due within the week (`/users/self/todo?include[]=ungraded_quizzes`)
if set == "todo"
  pq = c1.quizzes.create!(title: "Practice", quiz_type: "practice_quiz", due_at: Time.utc(2026, 12, 12), description: "<p>try</p>")
  pq.publish!
  # `include[]=grading_counts` (TeacherTodoMetricsQuery): a moderated assignment
  # before grades are published, and a grader whose visibilities include an
  # active temporary enrollment
  root.enable_feature!(:educator_dashboard)
  grader2, = make_user(root, "Grader Two")
  c1.enroll_ta(grader2, enrollment_state: "active")
  am = c1.assignments.create!(title: "Moderated", workflow_state: "published", submission_types: "online_text_entry",
                              points_possible: 10, moderated_grading: true, grader_count: 2, final_grader: teacher,
                              due_at: Time.utc(2026, 12, 14))
  [s1, s2].each { |u| am.submit_homework(u, body: "m") }
  [s1, s2].each { |u| am.grade_student(u, score: 5, grader: grader2, provisional: true) }
  # threshold 2 for s2 (in the moderation set), 1 for s1
  am.moderated_grading_selections.find_or_create_by!(student: s2)
  am.moderated_grading_selections.where(student: s1).delete_all
  ap = c1.assignments.create!(title: "Ungraded", workflow_state: "published", submission_types: "online_text_entry",
                              points_possible: 10, due_at: Time.utc(2026, 12, 1))
  [s1, s2].each { |u| ap.submit_homework(u, body: "u") }
  temp, = make_user(root, "Temp Teacher")
  sec_b = c1.course_sections.create!(name: "B")
  c1.enroll_ta(temp, section: sec_b, enrollment_state: "active", limit_privileges_to_course_section: true)
  te = c1.enroll_teacher(temp, enrollment_state: "active", allow_multiple_enrollments: true)
  te.update_columns(temporary_enrollment_source_user_id: teacher.id)
end

# planner notes
note = s1.planner_notes.create!(title: "Read", todo_date: Time.utc(2026, 12, 10), course: c1)
note2 = s1.planner_notes.create!(title: "Loose", todo_date: Time.utc(2026, 12, 11))
ovr = PlannerOverride.create!(plannable: a_plain, user: s1, marked_complete: false)

# planner overrides on must_mark_done module items (`sync_module_requirement_done`)
mod = c1.context_modules.create!(name: "Week")
a_mod = c1.assignments.create!(title: "Mark me", workflow_state: "published", submission_types: "none")
a_mod2 = c1.assignments.create!(title: "Marked", workflow_state: "published", submission_types: "none")
t1 = mod.add_item(type: "assignment", id: a_mod.id)
t2 = mod.add_item(type: "assignment", id: a_mod2.id)
mod.completion_requirements = { t1.id => { type: "must_mark_done" }, t2.id => { type: "must_mark_done" } }
mod.save!
t2.context_module_action(s1, :done)
ovr_mod = PlannerOverride.create!(plannable: a_mod2, user: s1, marked_complete: true)

puts({
  root: root.id, c1: c1.id, c2: c2.id, c3: c3.id, g1: g1.id, s1: s1.id, s2: s2.id, teacher: teacher.id,
  a_plain: a_plain.id, a_quiz: a_quiz.id, topic: topic.id, note: note.id, note2: note2.id, ovr: ovr.id, a_mod: a_mod.id, ovr_mod: ovr_mod.id,
  temp_p: Pseudonym.find_by(unique_id: "temp.teacher@example.com")&.id, si: StreamItem.where(asset: topic).first&.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, obs_p: obs_p.id, outsider_p: outsider_p.id, fr_p: fr_p.id
}.to_json)
