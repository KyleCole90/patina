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

def mk_user(name, root, sis_id: nil)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root, sis_user_id: sis_id)
  [u, p.id]
end

teacher, teacher_p = mk_user("Out Teacher", root)
student, student_p = mk_user("Out Student", root, sis_id: "STU-SIS-1")
outsider, outsider_p = mk_user("Out Outsider", root)

def build_course(tag, root, teacher, student)
  c = root.courses.create!(name: "Out Course #{tag}", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  rg = c.root_outcome_group
  o = c.created_learning_outcomes.create!(short_description: "Orig Outcome #{tag}", description: "plain")
  rg.add_outcome(o)
  subg = rg.child_outcome_groups.create!(context: c, title: "Sub Group #{tag}", description: "plain")
  { course_id: c.id, root_group_id: rg.id, sub_group_id: subg.id, outcome_id: o.id }
end

rails_fx = build_course("Rails", root, teacher, student)
rust_fx = build_course("Rust", root, teacher, student)

puts({
  root_id: root.id,
  teacher_p:,
  student_p:,
  outsider_p:,
  student_id: student.id,
  student_sis_id: "STU-SIS-1",
  rails: rails_fx,
  rust: rust_fx,
}.to_json)
