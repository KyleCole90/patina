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

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name, features_used: "cc_prefs")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  root.account_users.create!(user: u) if admin
  token = u.access_tokens.create!(purpose: "w7_page_k5").full_token
  { id: u.id, token: token, pseudonym_id: p.id }
end

# sub: K-5 with the classic font; root keeps the classic dashboard
sub = root.sub_accounts.create!(name: "K5 Sub")
sub2 = root.sub_accounts.create!(name: "K5 Sub Two")
[sub, sub2].each { |a| a.settings[:enable_as_k5_account] = { value: true, locked: true } }
sub2.settings[:use_classic_font_in_k5] = { value: true, locked: true }
root.settings[:k5_accounts] = [sub.id, sub2.id]
root.settings[:k5_classic_font_accounts] = [sub2.id]
root.save!
sub.save!
sub2.save!

def course_in(account, name, homeroom: false)
  c = account.courses.create!(name: name, workflow_state: "available")
  c.update!(homeroom_course: true) if homeroom
  c
end
k5c = course_in(sub, "Math")
k5c2 = course_in(sub, "Reading")
k5c2.update!(tab_configuration: [{ id: 5, hidden: true }])
home = course_in(sub, "Homeroom", homeroom: true)
cf = course_in(sub2, "Art")
plain = course_in(root, "Plain")

kstudent = mk_user(root, "K5 Student")
kteacher = mk_user(root, "K5 Teacher")
disabled = mk_user(root, "K5 Disabled")
classic = mk_user(root, "K5 Classic")
gradeshidden = mk_user(root, "K5 Hidden")
done = mk_user(root, "K5 Done")
outsider = mk_user(root, "Plain Student")
newbie = mk_user(root, "K5 Newbie")
extpref = mk_user(root, "K5 External Pref")
User.find(newbie[:id]).update!(features_used: nil)

k5c.enroll_student(User.find(kstudent[:id]), enrollment_state: "active")
home.enroll_student(User.find(kstudent[:id]), enrollment_state: "active")
k5c.enroll_teacher(User.find(kteacher[:id]), enrollment_state: "active")
home.enroll_teacher(User.find(kteacher[:id]), enrollment_state: "active")
k5c.enroll_teacher(User.find(disabled[:id]), enrollment_state: "active")
u = User.find(disabled[:id])
u.preferences[:elementary_dashboard_disabled] = true
u.save!
cf.enroll_student(User.find(classic[:id]), enrollment_state: "active")
k5c2.enroll_student(User.find(gradeshidden[:id]), enrollment_state: "active")
k5c.enroll_student(User.find(done[:id]), enrollment_state: "active").conclude
plain.enroll_student(User.find(outsider[:id]), enrollment_state: "active")
k5c.enroll_student(User.find(newbie[:id]), enrollment_state: "active")
u = User.find(kteacher[:id])
u.preferences[:selected_calendar_contexts] = ["course_#{k5c.id}"]
u.save!
# set_preference stores this key in user_preference_values (inline :external)
k5c.enroll_student(User.find(extpref[:id]), enrollment_state: "active")
k5c2.enroll_student(User.find(extpref[:id]), enrollment_state: "active")
User.find(extpref[:id]).set_preference(:selected_calendar_contexts, ["course_#{k5c2.id}", "course_#{k5c.id}"])

pteacher = mk_user(root, "Plain Teacher")
plain.enroll_teacher(User.find(pteacher[:id]), enrollment_state: "active")
# CREATION=anywhere|restricted: course creation settings on the root (wave 9)
if %w[anywhere restricted].include?(ENV["CREATION"])
  root.settings[:teachers_can_create_courses] = true
  root.settings[:students_can_create_courses] = true
  if ENV["CREATION"] == "restricted"
    root.settings[:teachers_can_create_courses_anywhere] = false
    root.settings[:students_can_create_courses_anywhere] = false
  end
  root.save!
end

puts JSON.generate({
  users: { kstudent:, kteacher:, disabled:, classic:, gradeshidden:, done:, outsider:, newbie:, extpref:, pteacher: },
  courses: { k5: k5c.id, plain: plain.id },
})
