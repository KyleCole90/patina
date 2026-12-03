# Seeds canvas_test_$SLOT for the grade_summary stale score_statistics case:
# per server a course with a teacher, two graded students, and a
# score_statistics row with no median (an "old" row), plus a student of
# another course (refused).
require "json"
tag = SecureRandom.hex(4)
root = Account.create!(name: "GS root #{tag}")
out = { "root_id" => root.id }
%w[rails rust].each do |side|
  course = root.courses.create!(name: "GS #{side} #{tag}", workflow_state: "available")
  teacher = User.create!(name: "GS Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  students = (1..2).map { |i| User.create!(name: "GS Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  a = course.assignments.create!(title: "GS a", points_possible: 10, workflow_state: "published")
  a.grade_student(students[0], grader: teacher, score: 7)
  a.grade_student(students[1], grader: teacher, score: 9)
  ScoreStatistic.where(assignment: a).delete_all
  ScoreStatistic.insert({ assignment_id: a.id, maximum: 9, minimum: 7, mean: 8, count: 2, root_account_id: course.root_account_id, created_at: Time.now, updated_at: Time.now })
  other = root.courses.create!(name: "GS other #{side} #{tag}", workflow_state: "available")
  stranger = User.create!(name: "GS Stranger")
  other.enroll_student(stranger, enrollment_state: "active")
  p = ->(u) { u.pseudonyms.first || u.pseudonyms.create!(unique_id: "gs#{u.id}@example.com", account: root) }
  out[side] = { course: course.id, a: a.id, s1: students[0].id, s2: students[1].id, t: teacher.id, x: stranger.id, sec: course.default_section.id, s1_p: p.(students[0]).id, t_p: p.(teacher).id, x_p: p.(stranger).id }
end
puts JSON.generate(out)
