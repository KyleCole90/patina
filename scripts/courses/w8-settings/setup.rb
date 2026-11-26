# frozen_string_literal: true
# Seeds the slot DB for the courses#settings gate 1 parity run.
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
root.manually_created_courses_account

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

sub = root.sub_accounts.create!(name: "Sub Account")
sub.sub_accounts.create!(name: "Nested Sub")
root.sub_accounts.create!(name: "Another Sub")
admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
ta = mk_user(root, "Limited TA")
student = mk_user(root, "Student User")
observer = mk_user(root, "Observer User")
outsider = mk_user(root, "Outsider User")

c1 = Course.create!(name: "Settings <Course>", course_code: "SET101", account: sub, root_account: root, workflow_state: "available")
c1.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c1.enroll_student(User.find(student[:id]), enrollment_state: "active")
s2 = c1.course_sections.create!(name: "Section B", sis_source_id: "SEC-B")
c1.enroll_ta(User.find(ta[:id]), section: s2, limit_privileges_to_course_section: true, enrollment_state: "active")
c1.enroll_user(User.find(observer[:id]), "ObserverEnrollment", enrollment_state: "active")
c1.course_sections.create!(name: "Empty Section", start_at: 1.day.ago, end_at: 1.month.from_now)
gs = c1.grading_standards.create!(title: "My Scheme", data: [["A", 0.9], ["B", 0.8], ["F", 0.0]])
c1.update!(grading_standard: gs)

c2 = Course.create!(name: "Unpublished Course", account: root, root_account: root)
c2.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")

c3 = Course.create!(name: "Dated Course", account: root, root_account: root, workflow_state: "available",
                    start_at: Time.utc(2026, 1, 5, 14), conclude_at: Time.utc(2026, 12, 20, 18),
                    restrict_enrollments_to_course_dates: true, license: "cc_by", locale: "es",
                    time_zone: "America/Denver", default_wiki_editing_roles: "teachers,students",
                    sis_source_id: "DATED-1")
c3.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c3.update!(allow_student_forum_attachments: false, tab_configuration: [{ "id" => 0 }, { "id" => 1, "hidden" => true }])
root.enable_feature!(:course_settings_navigation_react)

puts({ users: { admin:, teacher:, ta:, student:, observer:, outsider: }, c1: c1.id, c2: c2.id, c3: c3.id }.to_json)
