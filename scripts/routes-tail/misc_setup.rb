# Seeds canvas_test_$SLOT: admins include=uuid, course users with
# current_grading_period_scores.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
mk = lambda do |name|
  u = User.create!(name:)
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
admin, ap = mk.("MI Admin")
root.account_users.create!(user: admin)
t, tp = mk.("MI Teacher")
s, sp = mk.("MI Student")
c = root.courses.create!(name: "MI #{tag}", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
c.default_post_policy.update!(post_manually: false)
g = GradingPeriodGroup.create!(course: c, title: "G")
g.grading_periods.create!(title: "Now", start_date: 1.month.ago, end_date: 1.month.from_now)
g.grading_periods.create!(title: "Later", start_date: 2.months.from_now, end_date: 4.months.from_now)
a1 = c.assignments.create!(title: "Cur", due_at: 2.days.ago, points_possible: 10)
a1.grade_student(s, grader: t, score: 2)
a2 = c.assignments.create!(title: "Fut", due_at: 3.months.from_now, points_possible: 10)
a2.grade_student(s, grader: t, score: 7)
c2 = root.courses.create!(name: "MI none #{tag}", workflow_state: "available")
c2.enroll_teacher(t, enrollment_state: "active")
c2.enroll_student(s, enrollment_state: "active")
root.enable_feature!(:restrict_quantitative_data)
c3 = root.courses.create!(name: "MI rqd #{tag}", workflow_state: "available")
c3.restrict_quantitative_data = true
c3.save!
c3.enroll_teacher(t, enrollment_state: "active")
c3.enroll_student(s, enrollment_state: "active")
a3 = c3.assignments.create!(title: "R", points_possible: 10)
a3.grade_student(s, grader: t, score: 8)
pr = Progress.create!(context: a1, tag: "post_submissions", workflow_state: "completed", user: t)
pr.set_results(assignment_id: a1.id, posted_at: Time.zone.now, user_ids: [s.id])
pr.save!
pr2 = Progress.create!(context: a1, tag: "post_submissions", workflow_state: "completed", user: t)
pr2.set_results(posted_at: Time.now.in_time_zone("America/Denver"))
pr2.save!
fake = c.student_view_student
puts({ fake: fake.id, pr: pr.id, pr2: pr2.id, root: root.id, admin: ap, t: tp, s: sp, s_id: s.id, c: c.id, c2: c2.id }.to_json)
