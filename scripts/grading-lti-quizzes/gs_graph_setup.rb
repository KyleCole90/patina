# Seeds canvas_test_$SLOT: a course whose grade summary shows score details graphs,
# with and without score_statistics rows.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tp = mk(root, "Gs Teacher", tag)
students = (1..6).map { |i| mk(root, "Gs Student #{i}", tag) }
course = root.courses.create!(name: "GS #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
students.each { |s, _| course.enroll_student(s, enrollment_state: "active") }
st, sp = students.first
mkasg = ->(title, pp) { course.assignments.create!(title:, points_possible: pp, submission_types: "online_text_entry", workflow_state: "published") }
with_stats = mkasg.call("GS stats", 10)
students.each_with_index { |(s, _), i| with_stats.grade_student(s, grader: teacher, score: [3, 7.5, 9, 10, 4.25, 6][i]) }
thirds = mkasg.call("GS thirds", 3)
students.each_with_index { |(s, _), i| thirds.grade_student(s, grader: teacher, score: [1, 2, 3, 2, 1, 2][i]) }
partial = mkasg.call("GS partial", 20)
students.each_with_index { |(s, _), i| partial.grade_student(s, grader: teacher, score: [12, 15, 7, 1234.5 / 100, 9.333, 11][i]) }
over = mkasg.call("GS over", 5)
over.grade_student(st, grader: teacher, score: 6)
nostats = mkasg.call("GS no stats", 8)
nostats.grade_student(st, grader: teacher, score: 5.5)
commented = mkasg.call("GS comment only", 4)
commented.submit_homework(st, submission_type: "online_text_entry", body: "x")
commented.submission_for_student(st).add_comment(author: teacher, comment: "hi")
ScoreStatisticsGenerator.update_score_statistics(course.id)
ScoreStatistic.where(assignment_id: [nostats.id, commented.id, over.id]).delete_all
puts({ course: course.id, student: st.id, tp:, sp: }.to_json)
