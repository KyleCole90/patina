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
if ENV["CLASSIC"] != "1"
  root.enable_feature!(:widget_dashboard)
  root.enable_feature!(:educator_dashboard)
end
root.enable_feature!(:restrict_student_access) if ENV["RESTRICT"] == "1"
root.enable_feature!(:product_tours) if ENV["TOURS"] == "1"
root.enable_feature!(:new_user_tutorial) if ENV["TUTORIAL"] == "1"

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
user_ev = User.find(users[:teacher][:id]).calendar_events.create!(title: "Personal Event", start_at: Time.utc(2026, 12, 10, 16))
other = root.courses.create!(name: "Other", workflow_state: "available")
other_ev = other.calendar_events.create!(title: "Other event", start_at: Time.utc(2026, 12, 11, 15))
note = User.find(users[:opted_in][:id]).planner_notes.create!(title: "Note", todo_date: Time.utc(2026, 12, 9))
asg = c.assignments.create!(name: "Feedback Homework", due_at: Time.utc(2026, 12, 10, 18), submission_types: "online_text_entry", workflow_state: "published")
sub = asg.submit_homework(User.find(users[:opted_in][:id]), submission_type: "online_text_entry", body: "My work")
sub.add_comment(author: User.find(users[:teacher][:id]), comment: "<p>Great <b>job</b> &amp; well done!</p>")
if ENV["RQD"] == "1"
  root.enable_feature!(:restrict_quantitative_data)
  other.update!(restrict_quantitative_data: true)
  other.enroll_student(User.find(users[:opted_in][:id]), enrollment_state: "active")
  other.enroll_student(User.find(users[:admin][:id]), enrollment_state: "active")
  other.assignments.create!(name: "RQD Homework", due_at: Time.utc(2026, 12, 12, 18), points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
end
users.each_key do |k|
  users[k][:token] = User.find(users[k][:id]).access_tokens.create!(purpose: "gate").full_token
end
puts JSON.generate({ users:, course: c.id, event: ev.id, user_event: user_ev.id, other_event: other_ev.id, note: note.id, assignment: asg.id })
