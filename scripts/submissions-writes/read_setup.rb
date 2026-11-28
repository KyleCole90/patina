# Seeds canvas_test_$SLOT like submissions_api_spec "clear unread submissions",
# one twin course per server, plus a site admin.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
admin, ap = mk(root, "Ada Admin", tag)
Account.site_admin.account_users.create!(user: admin)
out = { root: root.id, admin: ap }
%w[a b].each do |side|
  teacher, tp = mk(root, "Tess #{side}", tag)
  student, sp = mk(root, "Stu #{side}", tag)
  course = root.courses.create!(name: "RD #{side} #{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  subs = 2.times.map do |i|
    a = course.assignments.create!(title: "a#{i}", points_possible: 10, workflow_state: "published")
    sub = a.submit_homework(student, body: "x")
    a.ensure_post_policy(post_manually: false)
    sub.update_columns(posted_at: Time.now.utc, workflow_state: "graded", score: 10)
    ContentParticipation.participate(content: sub, user: student, workflow_state: "unread", content_item: "grade")
    [a, sub]
  end
  # a third: graded with a teacher comment and no participation rows (add_missing)
  a3 = course.assignments.create!(title: "a3", points_possible: 10, workflow_state: "published")
  s3 = a3.submit_homework(student, body: "x")
  s3.update_columns(posted_at: Time.now.utc, workflow_state: "graded", score: 5)
  SubmissionComment.insert_all([{ submission_id: s3.id, author_id: teacher.id, comment: "c", context_type: "Course", context_id: course.id, root_account_id: root.id, created_at: Time.now, updated_at: Time.now }])
  ContentParticipationCount.find_by(user: student, context: course)&.refresh_unread_count
  out[side] = { course: course.id, section: course.default_section.id, a: subs[0][0].id, u: student.id, t: tp, s: sp }
end
puts out.to_json
