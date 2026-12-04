# frozen_string_literal: true

# Gate 1 seed for CreateDiscussionEntry on graded topics with overrides and
# module items. Section A has s1, section B has s2.
#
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

def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student A")
s2, s2_p = make_user(root, "Student B")
_outsider, outsider_p = make_user(root, "Outsider One")
c = root.courses.create!(name: "C1", workflow_state: "available")
sec_a = c.course_sections.create!(name: "A")
sec_b = c.course_sections.create!(name: "B")
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(s1, enrollment_state: "active", section: sec_a)
c.enroll_student(s2, enrollment_state: "active", section: sec_b)

def graded(c, teacher, title, only_visible: false)
  a = c.assignments.create!(title:, submission_types: "discussion_topic", points_possible: 10,
                            due_at: Time.utc(2027, 6, 1, 12), workflow_state: "published",
                            only_visible_to_overrides: only_visible)
  # the assignment made its own topic
  t = a.reload.discussion_topic
  t.update!(message: "<p>#{title}</p>", discussion_type: "threaded", workflow_state: "active")
  DiscussionTopic.where(id: t.id).update_all(user_id: teacher.id)
  t.reload
  [a, t]
end

a_sec, t_sec = graded(c, teacher, "Section override")
a_sec.assignment_overrides.create!(set: sec_a, due_at: Time.utc(2027, 6, 8, 12), due_at_overridden: true)
a_vis, t_vis = graded(c, teacher, "Only visible", only_visible: true)
a_vis.assignment_overrides.create!(set: sec_a, due_at: Time.utc(2027, 6, 9, 12), due_at_overridden: true)
a_mod, t_mod = graded(c, teacher, "Assignment tag")
a_top, t_top = graded(c, teacher, "Topic tag")
t_plain = c.discussion_topics.create!(title: "Plain", message: "<p>Plain</p>", user: teacher, discussion_type: "threaded")
m = c.context_modules.create!(name: "M1")
tag_a = m.add_item(type: "assignment", id: a_mod.id)
tag_t = m.add_item(type: "discussion_topic", id: t_top.id)
t_modplain = c.discussion_topics.create!(title: "Module plain", message: "<p>Module plain</p>", user: teacher, discussion_type: "threaded")
m2 = c.context_modules.create!(name: "M2")
tag_p = m2.add_item(type: "discussion_topic", id: t_modplain.id)
m2.update!(completion_requirements: { tag_p.id => { type: "must_contribute" } })
m.update!(completion_requirements: { tag_a.id => { type: "must_contribute" }, tag_t.id => { type: "must_contribute" } })
SubmissionLifecycleManager.recompute_course(c, assignments: [a_sec, a_vis, a_mod, a_top].map(&:id), run_immediately: true)
[t_sec, t_vis, t_mod, t_top, t_plain, t_modplain].each { |t| DiscussionTopic::MaterializedView.for(t).update_materialized_view(xlog_location: nil) }
m.relock_progressions
m2.relock_progressions
puts({ root: root.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
       t_sec: t_sec.id, t_vis: t_vis.id, t_mod: t_mod.id, t_top: t_top.id, t_plain: t_plain.id, t_modplain: t_modplain.id }.to_json)
