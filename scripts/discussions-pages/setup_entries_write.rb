# frozen_string_literal: true
# Seeds identical pairs of topics for discussion_entry#add_entry and #add_reply parity checks (slot 10).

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
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "EntriesWriteCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
outsider, o_ps = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

t_a = t_b = e_a = e_b = rip_a = rip_b = rip_ea = rip_eb = nil
Timecop.freeze(now) do
  t_a = course.discussion_topics.create!(title: "ThreadedA", message: "<p>A</p>", user: teacher, discussion_type: "threaded")
  t_b = course.discussion_topics.create!(title: "ThreadedB", message: "<p>A</p>", user: teacher, discussion_type: "threaded")
  e_a = t_a.reply_from(user: teacher, text: "seed parent")
  e_b = t_b.reply_from(user: teacher, text: "seed parent")

  rip_a = course.discussion_topics.create!(title: "RipA", message: "<p>R</p>", user: teacher, discussion_type: "threaded", require_initial_post: true)
  rip_b = course.discussion_topics.create!(title: "RipB", message: "<p>R</p>", user: teacher, discussion_type: "threaded", require_initial_post: true)
  rip_ea = rip_a.reply_from(user: teacher, text: "teacher seed")
  rip_eb = rip_b.reply_from(user: teacher, text: "teacher seed")
  ga = course.discussion_topics.build(title: "GradedA", message: "<p>g</p>", user: teacher, discussion_type: "threaded")
  ga.assignment = course.assignments.build(title: "GradedA", points_possible: 10, submission_types: "discussion_topic")
  ga.save!
  gb = course.discussion_topics.build(title: "GradedB", message: "<p>g</p>", user: teacher, discussion_type: "threaded")
  gb.assignment = course.assignments.build(title: "GradedB", points_possible: 10, submission_types: "discussion_topic")
  gb.save!
  @graded = [ga, gb]
  # differentiated: only visible to a section override the student is in
  section = course.course_sections.create!(name: "DA")
  @section_id = section.id
  # topics in a module that unlocks later: an update clears the locked users' stream items
  mod = course.context_modules.create!(name: "Later", unlock_at: now + 5.days)
  @ml = %w[A B].map do |x|
    t = course.discussion_topics.create!(title: "ML#{x}", message: "<p>ml</p>", user: teacher, workflow_state: "active")
    mod.add_item(type: "discussion_topic", id: t.id)
    t
  end
  @other_section_id = course.course_sections.create!(name: "Other").id
  course.enroll_student(student, section: section, enrollment_state: "active", allow_multiple_enrollments: true)
  @da = %w[A B].map do |x|
    t = course.discussion_topics.build(title: "DA#{x}", message: "<p>d</p>", user: teacher, discussion_type: "threaded")
    t.assignment = course.assignments.build(title: "DA#{x}", points_possible: 10, submission_types: "discussion_topic", only_visible_to_overrides: true)
    t.save!
    t.assignment.assignment_overrides.create!(set: section)
    SubmissionLifecycleManager.recompute(t.assignment)
    t
  end
end

puts JSON.generate(
  g_a: @graded[0].id,
  g_b: @graded[1].id,
  section_id: @section_id,
  ml_a: @ml[0].id,
  ml_b: @ml[1].id,
  other_section_id: @other_section_id,
  da_a: @da[0].id,
  da_b: @da[1].id,
  daa_asg: @da[0].assignment_id,
  dab_asg: @da[1].assignment_id,
  ga_asg: @graded[0].assignment_id,
  gb_asg: @graded[1].assignment_id,
  now: now.iso8601,
  course_id: course.id,
  t_a: t_a.id,
  t_b: t_b.id,
  e_a: e_a.id,
  e_b: e_b.id,
  rip_a: rip_a.id,
  rip_b: rip_b.id,
  rip_ea: rip_ea.id,
  rip_eb: rip_eb.id,
  teacher: t_ps,
  student: s_ps,
  outsider: o_ps
)
