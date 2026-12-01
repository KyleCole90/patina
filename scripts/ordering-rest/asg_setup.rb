# frozen_string_literal: true
# Gate 1 fixtures: assignments#show's override table (OverrideListPresenter)
# for the scenarios assignments_show_assign_to_spec builds, one course each,
# plus module overrides whose heap order differs from id order.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "asg_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk.call("ASG Teacher", "t")
outsider = mk.call("ASG Out", "o")
due_at = Time.zone.parse("2024-04-15")
unlock_at = Time.zone.parse("2024-04-10")
lock_at = Time.zone.parse("2024-04-20")
op = { due_at:, due_at_overridden: true, unlock_at:, unlock_at_overridden: true, lock_at:, lock_at_overridden: true }
cases = []
student_pid = nil
scenario = lambda do |name, &blk|
  course = Account.default.courses.create!(name: "ASG #{name}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  s1 = mk.call("Student 1", "#{name}_s1")
  s2 = mk.call("Student 2", "#{name}_s2")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  sec1 = course.course_sections.create!(name: "Section Alpha")
  sec2 = course.course_sections.create!(name: "Section Beta")
  cat = course.group_categories.create!(name: "Course Group")
  g1 = cat.groups.create!(name: "Course Group A", context: course)
  g2 = cat.groups.create!(name: "Course Group B", context: course)
  a = course.assignments.create!(name: "test assignment", points_possible: 25, workflow_state: "published")
  ctx = { course:, s1:, s2:, sec1:, sec2:, cat:, g1:, g2:, a: }
  ctx[:tests] = lambda do |object, types: %w[student section group], params: {}|
    if types.include?("student")
      so = object.assignment_overrides.create!(set_type: "ADHOC", title: "2 students", **params)
      so.assignment_override_students.create!(user: s1)
      so.assignment_override_students.create!(user: s2)
    end
    if types.include?("section")
      object.assignment_overrides.create!(set_type: "CourseSection", set_id: sec1.id, **params)
      object.assignment_overrides.create!(set_type: "CourseSection", set_id: sec2.id, **params)
    end
    if types.include?("group")
      object.assignment_overrides.create!(set_type: "Group", set_id: g1.id, **params)
      object.assignment_overrides.create!(set_type: "Group", set_id: g2.id, **params)
    end
  end
  blk.call(ctx)
  student_pid ||= s1.pseudonym.id
  path = "/courses/#{course.id}/assignments/#{a.id}"
  cases << [name, "GET", path, teacher.pseudonym.id, nil]
  cases << ["#{name} student", "GET", path, s1.pseudonym.id, nil]
end
scenario.call("everyone") { |c| c[:a].update!(due_at:, unlock_at:, lock_at:, only_visible_to_overrides: false) }
scenario.call("everyone_else") do |c|
  c[:a].update!(group_category: c[:cat], due_at:, unlock_at:, lock_at:, only_visible_to_overrides: false)
  p = op.dup
  c[:tests].call(c[:a], types: ["student"], params: p.merge!(due_at: due_at + 1.day))
  c[:tests].call(c[:a], types: ["section"], params: p.merge!(due_at: due_at + 2.days))
  c[:tests].call(c[:a], types: ["group"], params: p.merge!(due_at: due_at + 3.days))
end
scenario.call("only_visible") do |c|
  c[:a].update!(group_category: c[:cat], due_at:, unlock_at:, lock_at:, only_visible_to_overrides: true)
  p = op.dup
  c[:tests].call(c[:a], types: ["student"], params: p)
  c[:tests].call(c[:a], types: ["section"], params: p.merge!(due_at: due_at + 1.day))
  c[:tests].call(c[:a], types: ["group"], params: p.merge!(due_at: due_at + 2.days))
end
scenario.call("course_override") { |c| c[:a].assignment_overrides.create!(set_type: "Course", set_id: c[:course].id, due_at:, unlock_at:, lock_at:) }
scenario.call("unassign") do |c|
  c[:a].update!(group_category: c[:cat], due_at:, unlock_at:, lock_at:, only_visible_to_overrides: false)
  c[:tests].call(c[:a], params: op.merge(unassign_item: true))
end
modsc = lambda do |c|
  m = c[:course].context_modules.create!(name: "Module 1")
  m.add_item(type: "assignment", id: c[:a].id)
  m
end
scenario.call("module_inherited") do |c|
  m = modsc.call(c)
  c[:a].update!(group_category: c[:cat], due_at:, unlock_at:, lock_at:, only_visible_to_overrides: true)
  c[:tests].call(m)
  m.assignment_overrides.where(set_type: "CourseSection").first.touch
end
scenario.call("module_precedence") do |c|
  m = modsc.call(c)
  c[:a].update!(group_category: c[:cat], due_at:, unlock_at:, lock_at:, only_visible_to_overrides: false)
  c[:tests].call(m)
  c[:tests].call(c[:a], params: op)
end
scenario.call("module_and_assignment") do |c|
  m = modsc.call(c)
  c[:a].update!(group_category: c[:cat], due_at:, unlock_at:, lock_at:, only_visible_to_overrides: false)
  so = m.assignment_overrides.create!(set_type: "ADHOC", title: "2 students")
  so.assignment_override_students.create!(user: c[:s1])
  so.assignment_override_students.create!(user: c[:s2])
  m.assignment_overrides.create!(set_type: "CourseSection", set_id: c[:sec1].id)
  m.assignment_overrides.create!(set_type: "CourseSection", set_id: c[:sec2].id)
  so = c[:a].assignment_overrides.create!(set_type: "ADHOC", title: "2 students", **op)
  so.assignment_override_students.create!(user: c[:s1])
  so.assignment_override_students.create!(user: c[:s2])
  c[:a].assignment_overrides.create!(set_type: "Group", set_id: c[:g1].id, **op)
  c[:a].assignment_overrides.create!(set_type: "Group", set_id: c[:g2].id, **op)
  m.assignment_overrides.where(set_type: "CourseSection").order(:id).first.touch
end
scenario.call("module_partial") do |c|
  m = modsc.call(c)
  c[:a].update!(due_at:, only_visible_to_overrides: false)
  so = m.assignment_overrides.create!(set_type: "ADHOC", title: "x")
  so.assignment_override_students.create!(user: c[:s1])
  c[:a].assignment_overrides.create!(set_type: "CourseSection", set_id: c[:sec2].id, **op)
  c[:a].assignment_overrides.create!(set_type: "CourseSection", set_id: c[:sec1].id, **op.merge(due_at: nil))
end
[true, false].each do |cr|
  scenario.call("noop_cr_#{cr}") do |c|
    c[:course].update!(conditional_release: cr)
    c[:a].update!(due_at:, only_visible_to_overrides: false)
    c[:a].assignment_overrides.create!(set_type: "Noop", set_id: 1, title: "Mastery Paths")
    c[:a].assignment_overrides.create!(set_type: "CourseSection", set_id: c[:sec1].id, **op)
  end
end
cases << ["outsider", "GET", cases[0][2], outsider.pseudonym.id, nil]
puts "FIXTURES=" + JSON.generate(cases:, accept: "text/html")
