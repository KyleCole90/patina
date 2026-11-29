# frozen_string_literal: true
# Twin courses for PUT /courses/:id/assignments/:id/mute?status=false (unmute):
# a published moderated assignment and a manually posted plain one, with graded
# and ungraded unposted submissions.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "tgm_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("TGM Teacher", "t", tag)
s1 = mk("TGM Student 1", "s1", tag)
s2 = mk("TGM Student 2", "s2", tag)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "TGM", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
  mod = course.assignments.create!(title: "TGM Moderated", points_possible: 10, submission_types: "online_text_entry", moderated_grading: true,
                                   grader_count: 1, final_grader: teacher, workflow_state: "published")
  plain = course.assignments.create!(title: "TGM Plain", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  plain.post_policy.update!(post_manually: true)
  plain.grade_student(s1, grade: 7, grader: teacher)
  plain.hide_submissions
  plain.update_column(:muted, true)
  mod.update_columns(grades_published_at: Time.zone.parse("2026-01-02T03:04:05Z"), muted: true)
  mod.submissions.update_all(posted_at: nil)
  unmuted = course.assignments.create!(title: "TGM Unmuted", points_possible: 5, workflow_state: "published")
  unmuted.update_column(:muted, false)
  out[side] = { course: course.id, mod: mod.id, plain: plain.id, unmuted: unmuted.id, group: mod.assignment_group_id,
                teacher: teacher.pseudonym.id, student: s1.pseudonym.id, teacher_user: teacher.id, s1_user: s1.id, s2_user: s2.id,
                final_grader_id: teacher.id }
end
puts "FIXTURES=" + JSON.generate(out)
