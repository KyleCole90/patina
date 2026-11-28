# frozen_string_literal: true
# Fixtures for assignments#show for a module-locked student (classic and A2).
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sml_#{key}_#{tag}@example.com", account:)
  u
end
student = mk(account, "SML Student", "s", tag)
teacher = mk(account, "SML Teacher", "t", tag)
ids = { student: student.pseudonym.id, teacher: teacher.pseudonym.id }
{ classic: false, a2: true }.each do |kind, a2|
  course = account.courses.create!(name: "SML #{kind}", workflow_state: "available")
  a2 ? course.enable_feature!(:assignments_2_student) : course.disable_feature!(:assignments_2_student)
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_teacher(teacher, enrollment_state: "active")
  first = course.assignments.create!(title: "First & <One>", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
  gated = course.assignments.create!(title: "Gated", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
  later = course.assignments.create!(title: "Later Module", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
  dated = course.assignments.create!(title: "Dated In Module", points_possible: 5, submission_types: "online_text_entry",
                                     unlock_at: 3.days.from_now, workflow_state: "published")
  m1 = course.context_modules.create!(name: "Module <A>")
  t1 = m1.add_item(type: "assignment", id: first.id)
  m1.completion_requirements = { t1.id => { type: "must_submit" } }
  m1.save!
  m2 = course.context_modules.create!(name: "Module B")
  m2.update!(prerequisites: "module_#{m1.id}")
  m2.add_item(type: "assignment", id: gated.id)
  m3 = course.context_modules.create!(name: "Module C", unlock_at: 5.days.from_now)
  m3.add_item(type: "assignment", id: later.id)
  m4 = course.context_modules.create!(name: "Module D")
  m4.add_item(type: "assignment", id: dated.id)
  ids[kind] = { course: course.id, first: first.id, gated: gated.id, later: later.id, dated: dated.id }
end
puts "SML_FIXTURES=" + JSON.generate(ids)
