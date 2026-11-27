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
root.enable_feature!(:temporary_enrollments)
course = root.courses.create!(name: "TE Course", workflow_state: "available")
def mk(name, root)
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
admin, admin_p = mk("TE Admin", root)
root.account_users.create!(user: admin)
_outsider, outsider_p = mk("TE Outsider", root)
provider, _ = mk("TE Provider", root)
course.enroll_teacher(provider, enrollment_state: "active")
pairing = TemporaryEnrollmentPairing.create!(root_account: root, created_by: admin)
ids = %w[r u].to_h do |t|
  rec, _ = mk("TE Rec #{t}", root)
  e = course.enroll_user(rec, "TeacherEnrollment", enrollment_state: "active",
                         temporary_enrollment_source_user_id: provider.id,
                         temporary_enrollment_pairing_id: pairing.id,
                         start_at: 1.day.ago, end_at: 1.day.from_now)
  [t, e.id]
end
puts({ root_id: root.id, course_id: course.id, admin_p:, outsider_p:, e_rails: ids["r"], e_rust: ids["u"] }.to_json)
