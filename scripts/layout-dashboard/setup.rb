# frozen_string_literal: true
# Seeds slot DB for wave 7 page-k5 Gate 1 HTTP parity.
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
root.enable_feature!(:widget_dashboard)
root.enable_feature!(:educator_dashboard)
root.enable_feature!(:restrict_student_access) if ENV["RESTRICT"] == "1"
root.enable_feature!(:product_tours) if ENV["TOURS"] == "1"

def mk_user(root, name, pref: nil)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  unless pref.nil?
    u.preferences[:widget_dashboard_user_preference] = pref
    u.save!
  end
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  { id: u.id, pseudonym_id: p.id }
end

c = root.courses.create!(name: "Course", workflow_state: "available")
users = {
  opted_in: mk_user(root, "Opted In", pref: true),
  opted_out: mk_user(root, "Opted Out", pref: false),
  no_pref: mk_user(root, "No Pref"),
  teacher: mk_user(root, "Teacher", pref: true),
  done_teacher: mk_user(root, "Done Teacher", pref: true),
  admin: mk_user(root, "Admin", pref: true),
  observer: mk_user(root, "Observer", pref: true),
}
%i[opted_in opted_out no_pref].each { |k| c.enroll_student(User.find(users[k][:id]), enrollment_state: "active") }
c.enroll_teacher(User.find(users[:teacher][:id]), enrollment_state: "active")
c.enroll_teacher(User.find(users[:done_teacher][:id]), enrollment_state: "active").conclude
root.account_users.create!(user: User.find(users[:admin][:id]))
c.enroll_user(User.find(users[:observer][:id]), "ObserverEnrollment", enrollment_state: "active",
              associated_user_id: users[:opted_in][:id])
ev = c.calendar_events.create!(title: "Exam <b>", start_at: Time.utc(2026, 12, 10, 15))
other = root.courses.create!(name: "Other", workflow_state: "available")
other_ev = other.calendar_events.create!(title: "Other event", start_at: Time.utc(2026, 12, 11, 15))
note = User.find(users[:opted_in][:id]).planner_notes.create!(title: "Note", todo_date: Time.utc(2026, 12, 9))
users.each_key do |k|
  users[k][:token] = User.find(users[k][:id]).access_tokens.create!(purpose: "gate").full_token
end
puts JSON.generate({ users:, course: c.id, event: ev.id, other_event: other_ev.id, note: note.id })
