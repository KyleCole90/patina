# frozen_string_literal: true

# Gate 1 seed for assignment broadcasts in concluded courses: a teacher, a
# student and their observer in four courses (concluded by restricted dates,
# past conclude_at but unrestricted, ended term, open), each with a published
# assignment; the assignment notifications sent immediately.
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

def make_user(acct, name, channel: true)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm! if channel
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
obs, _ = make_user(root, "Observer One")
past = Time.utc(2026, 12, 1)
ended_term = root.enrollment_terms.create!(name: "Fall", end_at: past)
courses = {
  restricted: Course.create!(name: "Restricted", account: root, workflow_state: "available", conclude_at: past, restrict_enrollments_to_course_dates: true),
  unrestricted: Course.create!(name: "Unrestricted", account: root, workflow_state: "available", conclude_at: past),
  term_ended: Course.create!(name: "Term ended", account: root, workflow_state: "available", enrollment_term: ended_term),
  open: Course.create!(name: "Open", account: root, workflow_state: "available"),
}
courses.each_value do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
end
pubs = courses.transform_values do |c|
  a = c.assignments.create!(title: "Essay", due_at: Time.utc(2026, 12, 20, 23, 59), points_possible: 10, workflow_state: "published")
  a.update_columns(created_at: 2.days.ago, updated_at: 2.days.ago)
  a
end
["Assignment Created", "Assignment Changed", "Assignment Due Date Changed"].each do |n|
  Notification.create!(name: n, category: "TestImmediately")
end
Message.delete_all
DelayedMessage.delete_all
StreamItem.delete_all
puts({ root: root.id, teacher_p: teacher_p.id, s1_p: s1_p.id,
       **courses.transform_keys { |k| "c_#{k}" }.transform_values(&:id),
       **pubs.transform_keys { |k| "a_#{k}" }.transform_values(&:id) }.to_json)
