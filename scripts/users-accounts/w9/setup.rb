# frozen_string_literal: true
# Seeds the slot DB for the wave 9 account settings parity run.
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
sub = root.sub_accounts.create!(name: "Sub Account")

def mk_user(acct, root, name, admin: false)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  acct.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, root, "Admin User", admin: true)
subadmin = mk_user(sub, root, "Sub Admin", admin: true)
student = mk_user(root, root, "Student User")
c = Course.create!(name: "C", account: root, workflow_state: "available")
c.enroll_student(User.find(student[:id]), enrollment_state: "active")

variant = ENV.fetch("VARIANT", "custom")
case variant
when "custom"
  root.settings[:custom_help_links] = [
    { id: "link1", text: "Custom Link!", subtext: "sub", url: "https://example.com", type: "custom",
      available_to: %w[user student teacher admin observer unenrolled], is_featured: false, is_new: true },
    { id: "search_the_canvas_guides", type: "default", available_to: %w[student teacher] },
    { id: "report_a_problem", type: "default", available_to: %w[user] },
    { id: "gone_default", type: "default", available_to: %w[user] },
    { text: "Untyped <b>", url: "http://x.test", available_to: %w[admin] }
  ]
  root.settings[:new_custom_help_links] = true
when "legacy"
  root.settings[:custom_help_links] = [{ text: "Legacy", url: "http://legacy.test", available_to: %w[user] }]
when "plain"
  nil
end
root.settings[:help_link_name] = "Get Help" if variant == "legacy"
root.settings[:default_due_time] = { value: "13:00:00" } if variant == "plain"
root.save!
puts({ users: { admin:, subadmin:, student: }, account: root.id, sub: sub.id, variant: }.to_json)
