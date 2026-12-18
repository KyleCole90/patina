# frozen_string_literal: true

# w31 graphql gradebook/dashboard gate fixtures: the w30 seed plus a second
# section, student view, invited and observer enrollments, a grading
# standard, scores, a second (concluded) course and dashboard preferences.
# Writes the ids as JSON to ARGV[0].
require "json"
out = ARGV[0]
load File.join(__dir__, "../w30/seed.rb")
S = JSON.parse(File.read(out))
root = Account.default
course = Course.find(S["course"])
teacher = User.find(S["teacher_id"])
student = User.find(S["student_id"])
student2 = User.find(S["student2_id"])
tag = S["tag"]
mk = lambda do |name|
  u = User.create!(name: "W31 #{name}", sortable_name: "#{name}, W31", short_name: "w31 #{name.downcase}")
  p = u.pseudonyms.create!(unique_id: "w31_#{name.downcase}_#{tag}", account: root, sis_user_id: "sis_#{name.downcase}_#{tag}")
  u.communication_channels.create!(path: "w31_#{name.downcase}_#{tag}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  [u, p]
end
observer, obp = mk.call("Observer")
invitee, ivp = mk.call("Invitee")

section2 = course.course_sections.create!(name: "w31 section 2")
course.enroll_student(student2, section: section2, enrollment_state: "active", allow_multiple_enrollments: true)
course.enroll_student(invitee, enrollment_state: "invited")
oe = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe.update!(associated_user_id: student.id)
fake = course.student_view_student

gs = course.grading_standards.create!(title: "w31 scheme", data: [["A", 0.9], ["B", 0.8], ["C", 0.7], ["F", 0.0]])
course.update!(grading_standard: gs, default_view: "modules")
group2 = AssignmentGroup.find(S["assignment_group2"])
group2.update!(rules: "drop_lowest:1\ndrop_highest:0\nnever_drop:#{S["assignment2"]}\n", sis_source_id: "ag_sis_#{tag}")
a2 = Assignment.find(S["assignment2"])
a2.update!(grading_type: "letter_grade", peer_reviews: true, group_category: nil, unlock_at: Time.zone.parse("2026-12-01T00:00:00Z"),
           lock_at: Time.zone.parse("2026-12-30T00:00:00Z"), allowed_attempts: 3, allowed_extensions: ["pdf"])
a2.grade_student(student2, grade: "B", grader: teacher)
a4 = course.assignments.create!(title: "w31 excused", assignment_group: group2, points_possible: 2, submission_types: "on_paper",
                                workflow_state: "published", omit_from_final_grade: true)
a4.grade_student(student, excused: true, grader: teacher)
course.recompute_student_scores_without_send_later

# a second course: concluded for the student, favorited by the teacher
course2 = Course.create!(name: "W31 other #{tag}", course_code: "W31B", account: root, workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")
e2 = course2.enroll_student(student, enrollment_state: "active")
e2.conclude
course3 = Course.create!(name: "W31 unpublished #{tag}", course_code: "W31C", account: root, workflow_state: "claimed")
course3.enroll_teacher(teacher, enrollment_state: "active")
course3.enroll_student(student, enrollment_state: "active")
teacher.favorites.create!(context: course2)

# dashboard preferences: a position and a nickname
teacher.set_dashboard_positions({ "course_#{course.id}" => 2, "course_#{course2.id}" => 1 })
student.set_preference(:course_nicknames, course.id, "my w31 nick")
teacher.save!
student.save!
course.discussion_topics.create!(title: "w31 topic", message: "<p>s</p>", user: teacher, workflow_state: "active")

File.write(out, JSON.generate(S.merge(
  "observer_pid" => obp.id, "observer_id" => observer.id, "invitee_pid" => ivp.id, "invitee_id" => invitee.id,
  "section2" => section2.id, "fake_student_id" => fake.id, "grading_standard" => gs.id,
  "assignment4" => a4.id, "course2" => course2.id, "course3" => course3.id
)))
