# frozen_string_literal: true
# Fixture for the moderate page custom grade diff (moderated_marking_spec).
require "json"
Account.default.enable_feature!(:moderated_grading)
course = Course.create!(name: "moderated_course", account: Account.default, workflow_state: "available")
mk = lambda do |name, type|
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.delete(" ")}#{rand(1e9.to_i)}@example.com", account: Account.default)
  course.enroll_user(u, type, enrollment_state: "active")
  [u, p]
end
t1, p1 = mk.call("Teacher 1", "TeacherEnrollment")
t2, = mk.call("Teacher 2", "TeacherEnrollment")
t3, = mk.call("Teacher 3", "TeacherEnrollment")
s1, = mk.call("Some Student 1", "StudentEnrollment")
s2, = mk.call("Some Student 2", "StudentEnrollment")
a = course.assignments.create!(title: "Moderated Assignment1", grader_count: 2, final_grader_id: t1.id,
                               grading_type: "points", points_possible: 15,
                               submission_types: "online_text_entry", moderated_grading: true)
a.update(grader_count: 2)
[s1, s2].each { |s| a.submit_homework(s, body: "hi") }
a.grade_student(s1, grade: 15, grader: t2, provisional: true)
a.grade_student(s2, grade: 14, grader: t2, provisional: true)
a.grade_student(s1, grade: 13, grader: t3, provisional: true)
a.grade_student(s2, grade: 12, grader: t3, provisional: true)
a.moderation_graders.create!(user: t1, anonymous_id: "t1x#{rand(99)}", slot_taken: false) if ENV["T1_GRADER"]
warn "graders: #{a.moderation_graders.pluck(:user_id).inspect} t1=#{t1.id}"
File.write(ARGV[0], JSON.generate(course_id: course.id, assignment_id: a.id, pid: p1.id, s1: s1.id))
