# frozen_string_literal: true
# GET /grades with restrict_quantitative_data courses (student and teacher).
require_relative "_reset"
root = Account.default
root.enable_feature!(:restrict_quantitative_data)
root.settings[:restrict_quantitative_data] = { value: true, locked: true }
root.save!
student = User.create!(name: "Stu Dent", workflow_state: "registered")
sp = student.pseudonyms.create!(account: root, unique_id: "stu@example.com")
teacher = User.create!(name: "Tea Cher", workflow_state: "registered")
tp = teacher.pseudonyms.create!(account: root, unique_id: "tea@example.com")
admin = User.create!(name: "Ad Min", workflow_state: "registered")
ap = admin.pseudonyms.create!(account: root, unique_id: "adm@example.com")
root.account_users.create!(user: admin)
gs = GradingStandard.create!(context: root, title: "Pass/Fail-ish",
                             data: [["Great", 0.9], ["Okay-ish", 0.5], ["Nope", 0.0]])
sub = root.sub_accounts.create!(name: "Sub")
sub.update!(grading_standard_id: gs.id)
specs = [
  ["Default Scheme", root, nil, true, 82.5],
  ["Custom Scheme", root, gs.id, true, 61.0],
  ["Zero Scheme", root, 0, true, 95.0],
  ["Sub Account", sub, nil, true, 91.0],
  ["Plain", root, nil, false, 77.25],
  ["Ungraded", root, nil, true, nil],
]
specs.each do |name, acct, gsid, rqd, score|
  c = Course.create!(name:, account: acct, workflow_state: "available")
  c.update_columns(grading_standard_id: gsid)
  c.restrict_quantitative_data = rqd
  c.save!
  se = c.enroll_student(student, enrollment_state: "active")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_teacher(admin, enrollment_state: "active") if name == "Default Scheme" || name == "Plain"
  sc = se.find_score || se.scores.create!(course_score: true)
  sc.update_columns(current_score: score, final_score: score)
  CourseScoreStatistic.create!(course: c, average: score + 0.333, score_count: 1) if score
end
puts({ student: sp.id, teacher: tp.id, admin: ap.id }.to_json)
