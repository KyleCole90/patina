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

Account.site_admin
root = Account.default

teacher = User.create!(name: "W11 LocTeacher")
tp = teacher.pseudonyms.create!(unique_id: "w11_lt@example.com", password: "password123", password_confirmation: "password123", account: root)
t_tok = teacher.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w11").full_token

student = User.create!(name: "W11 LocStudent")
sp = student.pseudonyms.create!(unique_id: "w11_ls@example.com", password: "password123", password_confirmation: "password123", account: root)
s_tok = student.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w11").full_token

c_en = root.courses.create!(name: "W11 En Course", course_code: "EN101", locale: "en")
c_en.offer!
c_en.enroll_teacher(teacher, enrollment_state: "active")
c_en.enroll_student(student, enrollment_state: "active")

c_is = root.courses.create!(name: "W11 Is Course", course_code: "IS101", locale: "is")
c_is.offer!
c_is.enroll_teacher(teacher, enrollment_state: "active")

c_upd_rails = root.courses.create!(name: "W11 Upd Rails", course_code: "UR101")
c_upd_rails.offer!
c_upd_rails.enroll_teacher(teacher, enrollment_state: "active")

c_upd_rust = root.courses.create!(name: "W11 Upd Rust", course_code: "UX101")
c_upd_rust.offer!
c_upd_rust.enroll_teacher(teacher, enrollment_state: "active")

puts({
  c_en: c_en.id,
  c_is: c_is.id,
  c_upd_rails: c_upd_rails.id,
  c_upd_rust: c_upd_rust.id,
  t_tok: t_tok,
  s_tok: s_tok,
}.to_json)
