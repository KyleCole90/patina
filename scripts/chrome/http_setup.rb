# Runs under `rails runner` (test env, a slot's DB) for http_diff.py.
# Empties the DB, then builds users with logins and tokens, unread content
# shares and conversation counters, and a student view student. Prints the
# ids and tokens as JSON. With `feedback`, also turns on the feedback help
# links and the ada_chatbot flag.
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
course = Course.create!(account: root, name: "c", workflow_state: "available")

def login(name, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  [u, p, u.access_tokens.create!(purpose: "test").full_token]
end
student, student_p, student_tok = login("student", root)
sharer, sharer_p, sharer_tok = login("sharer", root)
course.enroll_teacher(sharer, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
export = course.content_exports.create!(user: sharer, export_type: "common_cartridge", workflow_state: "exported")
sent = sharer.sent_content_shares.create!(name: "a", content_export: export, read_state: "read")
sent.clone_for(student)
export2 = course.content_exports.create!(user: sharer, export_type: "common_cartridge", workflow_state: "exported")
sharer.sent_content_shares.create!(name: "b", content_export: export2, read_state: "read").clone_for(student)
student.received_content_shares.last.update!(read_state: "read")
export3 = course.content_exports.create!(user: sharer, export_type: "common_cartridge", workflow_state: "exported")
sharer.sent_content_shares.create!(name: "c", content_export: export3, read_state: "read").clone_for(student)
User.where(id: student).update_all(unread_conversations_count: 7)

if ARGV[0] == "feedback"
  Setting.set("show_feedback_link", "true")
  root.enable_feature!(:ada_chatbot)
end

fake = course.student_view_student
fake_p = fake.pseudonyms.first || fake.pseudonyms.create!(unique_id: "fake@example.com", account: root)

puts JSON.generate({
                     student: student_tok, sharer: sharer_tok,
                     student_id: student.id, sharer_id: sharer.id,
                     student_p: student_p.id, sharer_p: sharer_p.id, fake_p: fake_p.id,
                     course: course.id
                   })
