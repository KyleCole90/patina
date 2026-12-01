# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for routes-grading-content gate 1 (both servers
# read the same rows). Prints one JSON line of ids and tokens.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
# every table, so each seed starts every id sequence at 1
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE")
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

site_admin = Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
dev_key = DeveloperKey.default
sub = root.sub_accounts.create!(name: "Sub")

def make_user(root, dev_key, name)
  u = User.create!(name:, sortable_name: name, short_name: name, workflow_state: "registered")
  u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", "")}@example.com", password: "password123", password_confirmation: "password123", workflow_state: "active")
  pseudonym = u.pseudonyms.first
  [u, u.access_tokens.create!(purpose: "rgc", root_account: root, developer_key: dev_key).full_token, pseudonym.id]
end

admin, admin_tok, admin_pseudonym = make_user(root, dev_key, "Admin")
root.account_users.create!(user: admin)
teacher, teacher_tok, teacher_pseudonym = make_user(root, dev_key, "Teacher")
student, student_tok, student_pseudonym = make_user(root, dev_key, "Student")
outsider, outsider_tok, outsider_pseudonym = make_user(root, dev_key, "Outsider")

term = root.enrollment_terms.create!(name: "T", workflow_state: "active")
c1 = sub.courses.create!(name: "C1", workflow_state: "available", enrollment_term: term, root_account: root)
c2 = root.courses.create!(name: "C2", workflow_state: "available", enrollment_term: term)
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(student, enrollment_state: "active")
c2.enroll_teacher(outsider, enrollment_state: "active")

t = Time.utc(2026, 5, 1, 10)
Timecop.freeze(t) do
  @bd1 = c1.blackout_dates.create!(start_date: "2026-06-10", end_date: "2026-06-12", event_title: "Break B")
  @bd2 = c1.blackout_dates.create!(start_date: "2026-06-01", end_date: "2026-06-01", event_title: "Break A")
  @bd3 = c2.blackout_dates.create!(start_date: "2026-07-01", end_date: "2026-07-02", event_title: "Other")
  @bda = root.blackout_dates.create!(start_date: "2026-08-01", end_date: "2026-08-02", event_title: "Acct")
  @bds = sub.blackout_dates.create!(start_date: "2026-08-05", end_date: "2026-08-06", event_title: "Sub acct")
end

p1 = c1.wiki_pages.create!(title: "Second Page", body: "<p>hi</p>", workflow_state: "active")
p1.update!(body: "<p>v2</p>")
gcat = c1.group_categories.create!(name: "Projects")
g1 = c1.groups.create!(name: "G1", group_category: gcat)
g1.add_user(student)
gp = g1.wiki_pages.create!(title: "Group Page", body: "<p>g</p>", workflow_state: "active")
g2 = c1.groups.create!(name: "G2 no wiki", group_category: gcat)

ce_t = ContentExport.create!(context: teacher, user: teacher, export_type: "user_data", workflow_state: "exported", progress: 100)
ce_s = ContentExport.create!(context: student, user: student, export_type: "user_data", workflow_state: "created", progress: 0)

mod1 = c1.context_modules.create!(name: "Module 1")
asg = c1.assignments.create!(title: "A1", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
asg_sub = asg.submit_homework(student, body: "hello", submission_type: "online_text_entry")
quiz = c1.quizzes.create!(title: "Q1", quiz_type: "assignment", workflow_state: "available")
qg = quiz.quiz_groups.create!(name: "G", pick_count: 1, question_points: 2)
qq = quiz.quiz_questions.create!(question_data: { question_name: "QQ", question_type: "true_false_question", question_text: "T?", points_possible: 1,
                                                  answers: [{ text: "True", weight: 100 }, { text: "False", weight: 0 }] })
quiz.generate_quiz_data
quiz.published_at = Time.now
quiz.workflow_state = "available"
quiz.save!
qs = quiz.generate_submission(student)
Quizzes::SubmissionGrader.new(qs).grade_submission
ep = Eportfolio.create!(user: student, name: "Student EP")

puts({
  mod1: mod1.id, asg: asg.id, sub_user: student.id, quiz: quiz.id, qg: qg.id, qq: qq.id, qs: qs.id, ep: ep.id,
  ce_t: ce_t.id, ce_s: ce_s.id,
  p1_url: p1.url, p1_id: p1.id, g1: g1.id, g2: g2.id, gp_url: gp.url, gp_id: gp.id,
  root_id: root.id, sub_id: sub.id, c1: c1.id, c2: c2.id,
  bd1: @bd1.id, bd2: @bd2.id, bd3: @bd3.id, bda: @bda.id, bds: @bds.id,
  admin_pseudonym:, teacher_pseudonym:, student_pseudonym:, outsider_pseudonym:,
  admin_token: admin_tok, teacher_token: teacher_tok, student_token: student_tok, outsider_token: outsider_tok
}.to_json)
