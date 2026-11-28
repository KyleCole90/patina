# frozen_string_literal: true
# Fixtures for assignments#edit/#new with a custom grading standard: the course's own,
# a sub-account's default, and an assignment's own standard with a graded submission.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "EGS Teacher")
teacher.pseudonyms.create!(unique_id: "egs_t_#{tag}@example.com", account:)
student = User.create!(name: "EGS Student")
student.pseudonyms.create!(unique_id: "egs_s_#{tag}@example.com", account:)
data = [["Top", 0.875], ["Mid", 0.6], ["Low", 0]] # an Integer bound prints as "0"

own = account.courses.create!(name: "EGS own", workflow_state: "available")
own_gs = own.grading_standards.create!(title: "Course <Scale>", data:)
own.update!(grading_standard: own_gs)

sub = account.sub_accounts.create!(name: "EGS sub #{tag}")
sub_gs = sub.grading_standards.create!(title: "Sub Scale", data: [["Pass", 0.5], ["Fail", 0.0]])
sub.update!(grading_standard: sub_gs)
subc = sub.courses.create!(name: "EGS sub course", workflow_state: "available")

arch = account.courses.create!(name: "EGS archived", workflow_state: "available")
arch_gs = arch.grading_standards.create!(title: "Archived Scale", data: { "A" => 0.9, "F" => 0 }, workflow_state: "archived")
arch.update!(grading_standard_id: arch_gs.id)

plain = account.courses.create!(name: "EGS plain", workflow_state: "available")
asg_gs = plain.grading_standards.create!(title: "Asg Scale", data: [["Yes", 0.7], ["No", 0.0]])

out = { teacher: teacher.pseudonym.id }
[[own, "own"], [subc, "sub"], [plain, "plain"], [arch, "arch"]].each do |c, key|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  a = c.assignments.create!(title: "EGS #{key}", points_possible: 10, grading_type: "letter_grade", workflow_state: "published")
  out[key] = { course: c.id, asg: a.id }
end
graded = plain.assignments.create!(title: "EGS graded", points_possible: 10, grading_type: "letter_grade",
                                   grading_standard: asg_gs, workflow_state: "published")
graded.grade_student(student, grade: "Yes", grader: teacher)
out["graded"] = { course: plain.id, asg: graded.id }
puts "EGS_FIXTURES=" + JSON.generate(out)
