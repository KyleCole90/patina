# Seeds canvas_test_$SLOT: a moderated assignment with provisional grades
# (teacher, TA, final), a non-moderated one, anonymous grading, for
# include[]=provisional_grades. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
ta, tta = mk(root, "Tad Assistant", tag)
s1, = mk(root, "Stu One", tag)
s2, = mk(root, "Stu Two", tag)
course = root.courses.create!(name: "PG #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_ta(ta, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
out = { course: course.id, teacher: tt, ta: tta, s1: s1.id }
[false, true].each do |anon|
  a = course.assignments.create!(title: "Mod #{anon}", grading_type: "letter_grade", points_possible: 10,
                                 moderated_grading: true, grader_count: 2, final_grader: teacher,
                                 anonymous_grading: anon, graders_anonymous_to_graders: anon)
  sub = a.submit_homework(s1, body: "nice work")
  a.grade_student(s1, grade: "B", grader: ta, provisional: true)
  a.grade_student(s1, grade: "A", grader: teacher, provisional: true)
  sub.provisional_grades.create!(scorer: teacher, final: true, score: 9)
  a.submit_homework(s2, body: "meh")
  out[anon ? :anon : :mod] = a.id
end
out[:plain] = course.assignments.create!(title: "Plain", points_possible: 5).id
puts out.to_json
