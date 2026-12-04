# frozen_string_literal: true

# Gate 1 seed for the discussion "not found" family: course c1 (teacher, student),
# course c2 (teacher2 only) whose topic and entry nobody in c1 can read, and an
# outsider with no enrollment.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
teacher2, teacher2_p = make_user(root, "Teacher Two")
_outsider, outsider_p = make_user(root, "Outsider One")
reader, reader_p = make_user(root, "Reader One")
c1 = root.courses.create!(name: "C1", workflow_state: "available")
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(student, enrollment_state: "active")
c1.enroll_student(reader, enrollment_state: "active")
c2 = root.courses.create!(name: "C2", workflow_state: "available")
c2.enroll_teacher(teacher2, enrollment_state: "active")

t1 = c1.discussion_topics.create!(title: "T1", message: "<p>hi</p>", user: teacher, discussion_type: "threaded", workflow_state: "active")
e1 = t1.discussion_entries.create!(user: teacher, message: "<p>first</p>")
r1 = t1.discussion_entries.create!(user: student, message: "<p>reply</p>", parent_entry: e1)
t2 = c2.discussion_topics.create!(title: "T2", message: "<p>other</p>", user: teacher2, discussion_type: "threaded", workflow_state: "active")
e2 = t2.discussion_entries.create!(user: teacher2, message: "<p>other entry</p>")
ann = c2.announcements.create!(title: "A2", message: "<p>ann</p>", user: teacher2)
[t1, t2].each { |t| DiscussionTopic::MaterializedView.for(t).update_materialized_view(xlog_location: nil) }

puts({ root: root.id, teacher_p: teacher_p.id, student_p: student_p.id, teacher2_p: teacher2_p.id,
       outsider_p: outsider_p.id, reader_p: reader_p.id, c1: c1.id, c2: c2.id, t1: t1.id, e1: e1.id, r1: r1.id, t2: t2.id,
       e2: e2.id, ann: ann.id }.to_json)
