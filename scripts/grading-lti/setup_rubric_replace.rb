# frozen_string_literal: true
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
root = Account.default
course = root.courses.create!(name: "RR Course", workflow_state: "available")
teacher = User.create!(name: "RR Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "rr_teacher@example.com", account: root).id
course.enroll_teacher(teacher, enrollment_state: "active")
student = User.create!(name: "RR Student")
student_p = student.pseudonyms.create!(unique_id: "rr_student@example.com", account: root).id
course.enroll_student(student, enrollment_state: "active")
crit = { criteria: { "0" => { description: "C", points: 4, ratings: { "0" => { description: "F", points: 4 }, "1" => { description: "N", points: 0 } } } } }
twins = %w[r u].to_h do |t|
  a = course.assignments.create!(title: "RR A #{t}", points_possible: 4)
  old = course.rubrics.create!(title: "RR Old #{t}", user: teacher)
  old.update_criteria(crit.merge(title: "RR Old #{t}"))
  old_assoc = old.associate_with(a, course, purpose: "grading", use_for_grading: true)
  peer = User.create!(name: "RR Peer #{t}")
  course.enroll_student(peer, enrollment_state: "active")
  sub = a.find_or_create_submission(student)
  req = AssessmentRequest.create!(user: student, asset: sub, assessor_asset: a.find_or_create_submission(peer), assessor: peer, rubric_association: old_assoc)
  new = course.rubrics.create!(title: "RR New #{t}", user: teacher)
  new.update_criteria(crit.merge(title: "RR New #{t}"))
  [t, { a: a.id, old: old.id, old_assoc: old_assoc.id, new: new.id, req: req.id }]
end
puts({ root_id: root.id, course_id: course.id, teacher_p:, student_p:, twins: }.to_json)
