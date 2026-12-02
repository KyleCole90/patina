# frozen_string_literal: true

# Seeds canvas_test_4 for Area H (quizzes, quiz_groups, quiz_questions, question_banks, assessment_questions, dashboard todo).
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE")
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
dev_key = DeveloperKey.default

def make_user(root, dev_key, name)
  u = User.create!(name:, sortable_name: name, short_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", "")}@example.com",
                           password: "password123", password_confirmation: "password123", workflow_state: "active")
  [u, u.access_tokens.create!(purpose: "bp", root_account: root, developer_key: dev_key).full_token, p.id]
end

admin, admin_tok, admin_p = make_user(root, dev_key, "Admin")
root.account_users.create!(user: admin)
teacher, teacher_tok, teacher_p = make_user(root, dev_key, "Teacher")
student, student_tok, student_p = make_user(root, dev_key, "Student")
outsider, outsider_tok, outsider_p = make_user(root, dev_key, "Outsider")

term = root.enrollment_terms.create!(name: "T", workflow_state: "active")
master = root.courses.create!(name: "Master Quizzes", workflow_state: "available", enrollment_term: term)
child = root.courses.create!(name: "Child Quizzes", workflow_state: "available", enrollment_term: term)
other = root.courses.create!(name: "Other", workflow_state: "available", enrollment_term: term)

master.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_teacher(teacher, enrollment_state: "active")
child.enroll_student(student, enrollment_state: "active")
other.enroll_teacher(outsider, enrollment_state: "active")

tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
sub = tpl.add_child_course!(child)

def link_bp(tpl, sub, m_obj, c_obj, restrictions)
  mct = tpl.content_tag_for(m_obj)
  mct.update!(restrictions:)
  c_obj.update_columns(migration_id: mct.migration_id)
  sub.content_tag_for(c_obj)
end

mq_locked = master.quizzes.create!(title: "Locked Quiz", description: "<p>lock</p>", quiz_type: "assignment", workflow_state: "available", published_at: Time.utc(2026, 5, 1))
cq_locked = child.quizzes.create!(title: "Locked Quiz", description: "<p>lock</p>", quiz_type: "assignment", workflow_state: "available", published_at: Time.utc(2026, 5, 1))
link_bp(tpl, sub, mq_locked, cq_locked, { content: true, points: true })

mq_unlocked = master.quizzes.create!(title: "Unlocked Quiz", description: "<p>u</p>", quiz_type: "assignment", workflow_state: "available", published_at: Time.utc(2026, 5, 1))
cq_unlocked = child.quizzes.create!(title: "Unlocked Quiz", description: "<p>u</p>", quiz_type: "assignment", workflow_state: "available", published_at: Time.utc(2026, 5, 1))
link_bp(tpl, sub, mq_unlocked, cq_unlocked, {})

mq_del = master.quizzes.create!(title: "Del Quiz", workflow_state: "unpublished")
cq_del = child.quizzes.create!(title: "Del Quiz", workflow_state: "unpublished")
link_bp(tpl, sub, mq_del, cq_del, {})

mq_del_web = master.quizzes.create!(title: "Del Web Quiz", workflow_state: "unpublished")
cq_del_web = child.quizzes.create!(title: "Del Web Quiz", workflow_state: "unpublished")
link_bp(tpl, sub, mq_del_web, cq_del_web, {})

# Quiz groups & questions on locked and unlocked child quizzes
qg_locked = cq_locked.quiz_groups.new(name: "Locked Group", pick_count: 1, question_points: 5)
qg_locked.skip_downstream_changes!
qg_locked.save!
qq_locked = cq_locked.quiz_questions.new(question_data: { name: "Q1", question_type: "essay_question", question_text: "Hi", points_possible: 1 })
qq_locked.skip_downstream_changes!
qq_locked.save!

qg_unlocked = cq_unlocked.quiz_groups.new(name: "Unlocked Group", pick_count: 1, question_points: 5)
qg_unlocked.skip_downstream_changes!
qg_unlocked.save!
qq_unlocked = cq_unlocked.quiz_questions.new(question_data: { name: "Q2", question_type: "essay_question", question_text: "Hi", points_possible: 1 })
qq_unlocked.skip_downstream_changes!
qq_unlocked.save!
qq_unlocked_del = cq_unlocked.quiz_questions.new(question_data: { name: "Q3", question_type: "essay_question", question_text: "Del", points_possible: 1 })
qq_unlocked_del.skip_downstream_changes!
qq_unlocked_del.save!

# Question banks & assessment questions
mb_locked = master.assessment_question_banks.create!(title: "Locked Bank")
cb_locked = child.assessment_question_banks.create!(title: "Locked Bank")
link_bp(tpl, sub, mb_locked, cb_locked, { content: true })
aq_locked = cb_locked.assessment_questions.new(name: "AQ Locked", question_data: { question_name: "AQ Locked", question_type: "essay_question", question_text: "Hi", points_possible: 1 })
aq_locked.skip_downstream_changes!
aq_locked.save!

mb_unlocked = master.assessment_question_banks.create!(title: "Unlocked Bank")
cb_unlocked = child.assessment_question_banks.create!(title: "Unlocked Bank")
link_bp(tpl, sub, mb_unlocked, cb_unlocked, {})
aq_unlocked = cb_unlocked.assessment_questions.new(name: "AQ Unlocked", question_data: { question_name: "AQ Unlocked", question_type: "essay_question", question_text: "Hi", points_possible: 1 })
aq_unlocked.skip_downstream_changes!
aq_unlocked.save!
aq_del = cb_unlocked.assessment_questions.new(name: "AQ Del", question_data: { question_name: "AQ Del", question_type: "essay_question", question_text: "Del", points_possible: 1 })
aq_del.skip_downstream_changes!
aq_del.save!

mb_del = master.assessment_question_banks.create!(title: "Del Bank")
cb_del = child.assessment_question_banks.create!(title: "Del Bank")
link_bp(tpl, sub, mb_del, cb_del, {})

puts JSON.generate({
  root_id: root.id,
  admin_token: admin_tok, admin_pseudonym: admin_p,
  teacher_token: teacher_tok, teacher_pseudonym: teacher_p,
  student_token: student_tok, student_pseudonym: student_p,
  outsider_token: outsider_tok, outsider_pseudonym: outsider_p,
  master_id: master.id,
  child_id: child.id,
  mq_locked_id: mq_locked.id,
  cq_locked_id: cq_locked.id,
  cq_unlocked_id: cq_unlocked.id,
  cq_del_id: cq_del.id,
  cq_del_web_id: cq_del_web.id,
  qg_locked_id: qg_locked.id,
  qg_unlocked_id: qg_unlocked.id,
  qq_locked_id: qq_locked.id,
  qq_unlocked_id: qq_unlocked.id,
  qq_unlocked_del_id: qq_unlocked_del.id,
  cb_locked_id: cb_locked.id,
  cb_unlocked_id: cb_unlocked.id,
  cb_del_id: cb_del.id,
  aq_locked_id: aq_locked.id,
  aq_unlocked_id: aq_unlocked.id,
  aq_del_id: aq_del.id,
})
