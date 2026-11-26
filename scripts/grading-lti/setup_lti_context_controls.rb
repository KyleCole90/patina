# Runs under `rails runner` (test env) for http_diff_lti_context_controls.py.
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
root.enable_feature!(:lti_registrations_next)
sub_acc = root.sub_accounts.create!(name: "Dept")

def mk_user(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, p.id]
end
admin, admin_p = mk_user("admin")
root.account_users.create!(user: admin)
teacher, teacher_p = mk_user("teacher")
outsider, outsider_p = mk_user("outsider")

course = Course.create!(name: "CC Course", course_code: "CC1", account: sub_acc, workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

# LTI 1.1 tool (always available regardless of context controls)
t11 = root.context_external_tools.create!(
  name: "LTI 1.1 Tool",
  consumer_key: "k1",
  shared_secret: "s1",
  url: "http://example.com/11",
  settings: { course_navigation: { url: "http://example.com/11" } }
)

# Two LTI 1.3 tools with context controls:
# tool_on: available=false at root, available=true at sub_acc -> available in course!
# tool_off: available=true at root, available=false at course -> hidden in course, visible in sub_acc!
def mk_13(root, name, url)
  dk = DeveloperKey.create!(name:, account: root, is_lti_key: true, public_jwk_url: "http://example.com/jwks", workflow_state: "active")
  reg = Lti::Registration.create!(
    name:,
    account: root,
    vendor: "Test",
    workflow_state: "on",
    admin_nickname: name,
    created_by: User.first,
    updated_by: User.first
  )
  dk.update!(lti_registration: reg)
  t = root.context_external_tools.create!(
    name:,
    consumer_key: "k_#{dk.id}",
    shared_secret: "s_#{dk.id}",
    url:,
    developer_key: dk,
    lti_version: "1.3",
    settings: { course_navigation: { url: } }
  )
  [reg, t]
end

reg_on, t_on = mk_13(root, "LTI 1.3 On", "http://example.com/on")
reg_off, t_off = mk_13(root, "LTI 1.3 Off", "http://example.com/off")

Lti::ContextControl.create!(registration: reg_on, deployment: t_on, account: root, path: "a#{root.id}.", available: false, workflow_state: "active")
Lti::ContextControl.create!(registration: reg_on, deployment: t_on, account: sub_acc, path: "a#{root.id}.a#{sub_acc.id}.", available: true, workflow_state: "active")

Lti::ContextControl.create!(registration: reg_off, deployment: t_off, account: root, path: "a#{root.id}.", available: true, workflow_state: "active")
Lti::ContextControl.create!(registration: reg_off, deployment: t_off, course:, path: "a#{root.id}.a#{sub_acc.id}.c#{course.id}.", available: false, workflow_state: "active")

puts({
  root_id: root.id,
  sub_id: sub_acc.id,
  course_id: course.id,
  admin_p:,
  teacher_p:,
  outsider_p:
}.to_json)
