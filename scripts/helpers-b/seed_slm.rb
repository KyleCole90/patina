# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for helpers-misc Gate 1.
# Prints one JSON line with ids and access tokens.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

out = { root: root.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
s1, out[:s1_p] = make_user(root, "Student One")
s2, out[:s2_p] = make_user(root, "Student Two")
out[:admin_p] = out[:admin_p].id
out[:teacher_p] = out[:teacher_p].id
out[:s1_p] = out[:s1_p].id
out[:s2_p] = out[:s2_p].id

# `update_module_item_submissions`: graded items entering or leaving a
# module whose overrides assign it to Student One only.
course = root.courses.create!(name: "SLM Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
m_over = course.context_modules.create!(name: "Overridden")
m_plain = course.context_modules.create!(name: "Plain")
ov = m_over.assignment_overrides.create!(set_type: "ADHOC")
ov.assignment_override_students.create!(user: s1)
mk = ->(title) { course.assignments.create!(title:, workflow_state: "published", points_possible: 10, submission_types: "online_text_entry") }
a_loose = mk.("Loose")
a_in = mk.("Inside")
a_plain = mk.("Plain One")
a_plain2 = mk.("Plain Two")
topic = course.discussion_topics.create!(title: "Graded Topic", workflow_state: "active",
                                         assignment: course.assignments.create!(title: "Graded Topic", workflow_state: "published", points_possible: 5, submission_types: "discussion_topic"))
quiz = course.quizzes.create!(title: "Quiz One", workflow_state: "available")
quiz.publish!
t_in = m_over.add_item(type: "assignment", id: a_in.id)
t_plain = m_plain.add_item(type: "assignment", id: a_plain.id)
t_plain2 = m_plain.add_item(type: "assignment", id: a_plain2.id)
[a_loose, a_in, a_plain, a_plain2, topic.assignment, quiz.assignment].compact.each do |a|
  SubmissionLifecycleManager.recompute(a, update_grades: true, executing_user: nil)
end
out.merge!(course: course.id, m_over: m_over.id, m_plain: m_plain.id, a_loose: a_loose.id, a_in: a_in.id,
           a_plain: a_plain.id, topic: topic.id, quiz: quiz.id, t_in: t_in.id, t_plain: t_plain.id,
           t_plain2: t_plain2.id, s1: s1.id, s2: s2.id)
# `update_course_pace_module_items` on duplicated tags
paced = root.courses.create!(name: "Paced Course", workflow_state: "available")
paced.enable_course_paces = true
paced.save!
paced.enroll_teacher(teacher, enrollment_state: "active")
pm = paced.context_modules.create!(name: "Paced Module")
pa = paced.assignments.create!(title: "Paced Work", workflow_state: "published", points_possible: 3)
pt = pm.add_item(type: "assignment", id: pa.id)
pm.add_item(type: "context_module_sub_header", title: "Heading")
pace = paced.course_paces.create!(workflow_state: "active")
pace.course_pace_module_items.create!(module_item: pt, duration: 2)
pace.update!(published_at: Time.now.utc)
Progress.where(context: pace).delete_all
Delayed::Job.delete_all
out.merge!(paced: paced.id, pm: pm.id, pt: pt.id)
puts out.to_json
