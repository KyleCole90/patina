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
course = root.courses.create!(name: "RC Course", workflow_state: "available")
teacher = User.create!(name: "RC Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "rc_teacher@example.com", account: root).id
course.enroll_teacher(teacher, enrollment_state: "active")
student = User.create!(name: "RC Student")
student_p = student.pseudonyms.create!(unique_id: "rc_student@example.com", account: root).id
course.enroll_student(student, enrollment_state: "active")
crit = { criteria: { "0" => { description: "Crit", long_description: "", points: 5,
                              ratings: { "0" => { description: "Full", points: 5 }, "1" => { description: "None", points: 0 } } } } }
twins = %w[r u].to_h do |t|
  a1 = course.assignments.create!(title: "RC A1 #{t}", points_possible: 5)
  a2 = course.assignments.create!(title: "RC A2 #{t}", points_possible: 5)
  rubric = course.rubrics.create!(title: "RC Rubric #{t}", user: teacher)
  rubric.update_criteria(crit.merge(title: "RC Rubric #{t}"))
  rubric.associate_with(course, course, purpose: "bookmark")
  as1 = rubric.associate_with(a1, course, purpose: "grading")
  rubric.associate_with(a2, course, purpose: "grading")
  rubric.reload
  [t, { rubric_id: rubric.id, a1: a1.id, as1: as1.id, read_only: rubric.read_only, count: rubric.association_count,
        crit_id: rubric.criteria[0][:id], rating_ids: rubric.criteria[0][:ratings].pluck(:id) }]
end
puts({ root_id: root.id, course_id: course.id, teacher_p:, student_p:, twins: }.to_json)
