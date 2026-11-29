# frozen_string_literal: true

# Seeds canvas_test_<slot> for the modules-migrations parity diff:
# migrators with a migration_selection tool, the modules index for a
# non-member (401 page), and reorder_items in two identical paced courses
# (Rails reorders "a", Rust "b").
require "json"

Account.ensure_dummy_root_account
# the truncate keeps `versions`; ids restart, so stale rows would attach
Version.where(versionable_type: "AssignmentOverride").delete_all
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default
Account.site_admin.enable_feature!(:instui_for_import_page)

def make_user(name, unique_id, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id:, account: root, workflow_state: "active")
  [u, p.id]
end

teacher, teacher_pid = make_user("Prof Mig", "prof_mig@example.com", root)
_outsider, outsider_pid = make_user("Out Sider", "out_mig@example.com", root)

mig = Course.create!(name: "Mig Course", account: root, root_account: root, workflow_state: "available")
mig.enroll_teacher(teacher, enrollment_state: "active")
plain = Course.create!(name: "Plain Course", account: root, root_account: root, workflow_state: "available")
plain.enroll_teacher(teacher, enrollment_state: "active")
plain.quizzes.create!(title: "zq <b>")
plain.quizzes.create!(title: "Aq", lock_at: 2.days.from_now)
plain.quizzes.create!(title: "gone").destroy
gs = plain.grading_standards.create!(title: "Old", data: [["A", 0.9], ["F", 0]])
plain.update!(grading_standard: gs)
gs.destroy
warned = Course.create!(name: "Warn Course", account: root, root_account: root, workflow_state: "available")
warned.enroll_teacher(teacher, enrollment_state: "active")
wgs = warned.grading_standards.create!(title: "Old2", data: [["A", 0.9], ["F", 0]])
warned.assignments.create!(title: "Graded", grading_standard: wgs)
wgs.destroy
%w[zeta Alpha beta].each do |n|
  t = mig.context_external_tools.new(name: "#{n} import tool", consumer_key: "k", shared_secret: "s",
                                     url: "http://www.example.com/ims/lti")
  t.migration_selection = { url: "http://www.example.com/sel", text: (n == "beta") ? "" : "#{n} text",
                            selection_width: 500, selection_height: 500 }
  t.save!
end
other = mig.context_external_tools.new(name: "other tool", consumer_key: "k", shared_secret: "s",
                                       url: "http://www.example.com/ims/lti")
other.resource_selection = { url: "http://www.example.com/sel", text: "res" }
other.save!
root_tool = root.context_external_tools.new(name: "Account import", consumer_key: "k", shared_secret: "s",
                                            url: "http://www.example.com/ims/lti")
root_tool.migration_selection = { url: "http://www.example.com/sel" }
root_tool.save!

student, student_pid = make_user("Stud Mig", "stud_mig@example.com", root)
gp = Course.create!(name: "GP Course", account: root, root_account: root, workflow_state: "available")
gp.enroll_teacher(teacher, enrollment_state: "active")
gp.enroll_student(student, enrollment_state: "active")
group = root.grading_period_groups.create!(title: "GPs")
group.enrollment_terms << gp.enrollment_term
group.grading_periods.create!(title: "Past", start_date: 2.months.ago, end_date: 1.month.ago, close_date: 1.month.ago)
group.grading_periods.create!(title: "Now", start_date: 1.month.ago, end_date: 1.month.from_now)
gm = gp.context_modules.create!(name: "GP Mod")
old = gp.assignments.create!(title: "Old HW", due_at: 45.days.ago.change(usec: 0), workflow_state: "published", points_possible: 5)
cur = gp.assignments.create!(title: "Cur HW", due_at: 3.days.from_now.change(usec: 0), workflow_state: "published", points_possible: 5)
old.submit_homework(student, body: "done")
gm.add_item(type: "assignment", id: old.id)
gm.add_item(type: "assignment", id: cur.id)

root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
tagc = Course.create!(name: "Tag Course", account: root, root_account: root, workflow_state: "available")
tagc.enroll_teacher(teacher, enrollment_state: "active")
studs = (1..3).map do |i|
  u, = make_user("Tag Stud #{i}", "tag_stud#{i}@example.com", root)
  tagc.enroll_student(u, enrollment_state: "active")
  u
end
cat = tagc.group_categories.create!(name: "Tags", non_collaborative: true)
t1 = tagc.groups.create!(name: "Tag 1", group_category: cat, non_collaborative: true)
t2 = tagc.groups.create!(name: "Tag 2", group_category: cat, non_collaborative: true)
t1.add_user(studs[0])
t1.add_user(studs[1])
t2.add_user(studs[2])
collab = tagc.groups.create!(name: "Collab")
tag_mods = %w[a b].map do |k|
  m = tagc.context_modules.create!(name: "Tag #{k}")
  m.assignment_overrides.create!(set: t1)
  m.assignment_overrides.create!(set: t2)
  m.assignment_overrides.create!(set: collab)
  adhoc = m.assignment_overrides.create!(set_type: "ADHOC")
  adhoc.assignment_override_students.create!(user: studs[2])
  m.id
end
empty_mods = %w[a b].map { |k| tagc.context_modules.create!(name: "Plain #{k}").id }
tag_student_pid = studs[0].pseudonyms.first.id

paced = %w[a b].map do |k|
  c = Course.create!(name: "Paced #{k}", account: root, root_account: root, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.update!(enable_course_paces: true)
  m = c.context_modules.create!(name: "M")
  m2 = c.context_modules.create!(name: "M2")
  a1 = c.assignments.create!(title: "A1", workflow_state: "published")
  a2 = c.assignments.create!(title: "A2", workflow_state: "published")
  t1 = m.add_item(type: "assignment", id: a1.id)
  t2 = m.add_item(type: "assignment", id: a2.id)
  t3 = m.add_item(type: "context_module_sub_header", title: "Hdr")
  t4 = m2.add_item(type: "assignment", id: c.assignments.create!(title: "A3", workflow_state: "published").id)
  pace = c.course_paces.create!(workflow_state: "active", published_at: Time.zone.now)
  pace.course_pace_module_items.create!(module_item: t1, duration: 2)
  pace.course_pace_module_items.create!(module_item: t2, duration: 3)
  c.course_paces.create!(workflow_state: "unpublished")
  { course: c.id, mod: m.id, order: [t3.id, t1.id, t4.id, t2.id].join(",") }
end
Progress.delete_all
Delayed::Job.delete_all rescue nil

puts({ tagc: tagc.id, tag_mods:, empty_mods:, tag_student_pid:, teacher_pid:, outsider_pid:, student_pid:, gp: gp.id, mig: mig.id, plain: plain.id, warned: warned.id, paced: }.to_json)
