# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for grading-content-tail gate 1 (both servers
# read the same rows). Prints one JSON line of ids and tokens.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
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
  [u, u.access_tokens.create!(purpose: "gct", root_account: root, developer_key: dev_key).full_token, pseudonym.id]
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
c2.enroll_student(student, enrollment_state: "active")

# Enable Batch 2 feature flags on c1/sub; leave c2 disabled to test both paths
site_admin.enable_feature!(:block_content_editor_ai_alt_text)
sub.enable_feature!(:apply_score_to_ungraded)
sub.enable_feature!(:a11y_checker_ga1)
sub.enable_feature!(:block_content_editor)
c1.enable_feature!(:final_grades_override)
c1.enable_feature!(:block_content_editor_eap)
c1.update!(settings: c1.settings.merge(allow_final_grade_override: "true"))

p1 = c1.wiki_pages.create!(title: "Second Page", body: "<p>hi</p>", workflow_state: "active")
p1.update!(body: "<p>v2</p>")
gcat = c1.group_categories.create!(name: "Projects")
g1 = c1.groups.create!(name: "G1", group_category: gcat)
g1.add_user(student)
gp = g1.wiki_pages.create!(title: "Group Page", body: "<p>g</p>", workflow_state: "active")
g1_fp = c1.groups.create!(name: "G1FP", group_category: gcat)
g1_fp.add_user(student)
gfp = g1_fp.wiki_pages.create!(title: "Group Home", body: "<p>home</p>", workflow_state: "active")
g1_fp.wiki.set_front_page_url!(gfp.url)
g2 = c2.groups.create!(name: "G2 no flags", group_category: c2.group_categories.create!(name: "P2"))
g2.add_user(student)

# Batch 3: assignment groups + anonymous_id + audit event + submission comment
ag = c1.assignment_groups.create!(name: "AG1")
ag_del = c1.assignment_groups.create!(name: "AGDel")
ag_del2 = c1.assignment_groups.create!(name: "AGDel2")

mod1 = c1.context_modules.create!(name: "Module 1", workflow_state: "active")
asg = c1.assignments.create!(title: "A1", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published", assignment_group: ag)
asg_sub = asg.submit_homework(student, body: "hello", submission_type: "online_text_entry")
asg_sub.update_columns(submitted_at: Time.utc(2025, 1, 15, 12, 0, 0), updated_at: Time.utc(2025, 1, 15, 12, 0, 0))
asg_sub_anon = asg_sub.anonymous_id.presence || begin
  asg_sub.update!(anonymous_id: "ab12c")
  "ab12c"
end
sc = asg_sub.add_comment(author: teacher, comment: "Nice work on this submission.")
sc.update_columns(created_at: Time.utc(2025, 1, 15, 12, 0, 0), updated_at: Time.utc(2025, 1, 15, 12, 0, 0))
ev = AnonymousOrModerationEvent.create!(
  assignment: asg,
  submission: asg_sub,
  user: teacher,
  event_type: "submission_updated",
  payload: { grade: "9" }
)
ev.update_columns(created_at: Time.utc(2025, 1, 15, 12, 0, 0), updated_at: Time.utc(2025, 1, 15, 12, 0, 0))
asg2 = c2.assignments.create!(title: "A2", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")

# Batch 4: published module items for choose / edit_mastery_paths / sequence
tag_asg = mod1.add_item(type: "assignment", id: asg.id)
tag_page = mod1.add_item(type: "wiki_page", id: p1.id)

quiz = c1.quizzes.create!(title: "Q1", quiz_type: "assignment", workflow_state: "available")
qg = quiz.quiz_groups.create!(name: "G", pick_count: 1, question_points: 2)
qq = quiz.quiz_questions.create!(question_data: { question_name: "QQ", question_type: "true_false_question", question_text: "T?", points_possible: 1,
                                                  answers: [{ id: 1001, text: "True", weight: 100 }, { id: 1002, text: "False", weight: 0 }] })
quiz.generate_quiz_data
quiz.published_at = Time.now
quiz.workflow_state = "available"
quiz.save!
qs = quiz.generate_submission(student)
Quizzes::SubmissionGrader.new(qs).grade_submission
qs.update_columns(started_at: Time.utc(2025, 1, 15, 12, 0, 0), finished_at: Time.utc(2025, 1, 15, 12, 0, 0), updated_at: Time.utc(2025, 1, 15, 12, 0, 0))
qs.submission&.update_columns(submitted_at: Time.utc(2025, 1, 15, 12, 0, 0), updated_at: Time.utc(2025, 1, 15, 12, 0, 0))
quiz2 = c1.quizzes.create!(title: "Q2", quiz_type: "assignment", workflow_state: "unpublished")

# Batch 5: eportfolios (private + public), categories, entries, attachment, page_view
ep = Eportfolio.create!(user: student, name: "Student EP")
ep_cat1 = ep.eportfolio_categories.create!(name: "Cat 1")
ep_cat2 = ep.eportfolio_categories.create!(name: "Cat 2")
ep_ent1 = ep_cat1.eportfolio_entries.create!(eportfolio: ep, name: "Entry 1")
ep_ent2 = ep_cat1.eportfolio_entries.create!(eportfolio: ep, name: "Entry 2")
ep_ent1.update_columns(created_at: Time.utc(2025, 1, 15, 12, 0, 0), updated_at: Time.utc(2025, 1, 15, 12, 0, 0))
ep_ent2.update_columns(created_at: Time.utc(2025, 1, 15, 12, 5, 0), updated_at: Time.utc(2025, 1, 15, 12, 5, 0))
ep_att = student.attachments.create!(
  display_name: "note.txt",
  filename: "note.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("hello eportfolio")
)
ep_pub = Eportfolio.create!(user: student, name: "Public EP", public: true)
ep_pub_cat = ep_pub.eportfolio_categories.create!(name: "Home")
ep_pub_ent = ep_pub_cat.eportfolio_entries.create!(eportfolio: ep_pub, name: "Welcome")
ep_pub_ent.update_columns(created_at: Time.utc(2025, 1, 15, 12, 10, 0), updated_at: Time.utc(2025, 1, 15, 12, 10, 0))

PageView.create!(
  request_id: "11111111-2222-3333-4444-555555555555",
  user: student,
  account: root,
  context: c1,
  url: "http://example.com/courses/#{c1.id}",
  controller: "courses",
  action: "show",
  interaction_seconds: 12.5,
  user_request: true,
  render_time: 0.25,
  user_agent: "TestAgent",
  participated: false,
  http_method: "GET",
  remote_ip: "127.0.0.1",
  created_at: Time.utc(2025, 1, 15, 12, 0, 0),
  updated_at: Time.utc(2025, 1, 15, 12, 0, 0)
)

# Seed an active GradebookUpload on c2 for outsider so we cover show + new-redirect too
gb_prog = Progress.create!(context: c2, user: outsider, tag: "gradebook_upload", workflow_state: "queued")
gb_up = GradebookUpload.create!(course: c2, user: outsider, progress: gb_prog)

puts({
  mod1: mod1.id, tag_asg: tag_asg.id, tag_page: tag_page.id,
  ag: ag.id, ag_del: ag_del.id, ag_del2: ag_del2.id,
  asg: asg.id, asg2: asg2.id, asg_sub: asg_sub.id, asg_sub_anon:, sub_user: student.id,
  quiz: quiz.id, quiz2: quiz2.id, qg: qg.id, qq: qq.id, qs: qs.id, gb_up: gb_up.id,
  ep: ep.id, ep_uuid: ep.uuid, ep_cat1: ep_cat1.id, ep_cat2: ep_cat2.id,
  ep_ent1: ep_ent1.id, ep_ent2: ep_ent2.id, ep_att_uuid: ep_att.uuid,
  ep_pub: ep_pub.id, ep_pub_ent: ep_pub_ent.id,
  p1_url: p1.url, p1_id: p1.id, g1: g1.id, g1_fp: g1_fp.id, g2: g2.id, gp_url: gp.url, gp_id: gp.id, gfp_url: gfp.url,
  root_id: root.id, sub_id: sub.id, c1: c1.id, c2: c2.id,
  admin_id: admin.id, teacher_id: teacher.id, student_id: student.id, outsider_id: outsider.id,
  admin_pseudonym:, teacher_pseudonym:, student_pseudonym:, outsider_pseudonym:,
  admin_token: admin_tok, teacher_token: teacher_tok, student_token: student_tok, outsider_token: outsider_tok
}.to_json)
