# frozen_string_literal: true
# Twin courses: #show_moderate on an assignment that isn't moderated or published (RecordNotFound).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "m404_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("M404 Teacher", "t", tag)
s1 = mk("M404 Student", "s1", tag)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "M404", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  plain = course.assignments.create!(title: "Plain", workflow_state: "published")
  unpub = course.assignments.create!(title: "Unpub", moderated_grading: true, grader_count: 1, final_grader: teacher)
  unpub.update_column(:workflow_state, "unpublished")
  out[side] = { course: course.id, plain: plain.id, unpub: unpub.id, teacher: teacher.pseudonym.id, s1: s1.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
