# Removes the Site Admin account and its rows, so the next
# `Account.site_admin` creates it again. The teacher and course to call with
# are created first: creating a user asks for Site Admin.
require "json"
Account.site_admin
root = Account.default
t = User.create!(name: "SA T")
tp = root.pseudonyms.create!(user: t, unique_id: "sat-#{SecureRandom.hex(4)}").id
c = root.courses.create!(name: "SA C", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
conn = ActiveRecord::Base.connection
sa_id = Setting.get("site_admin_account_id", nil)
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  if sa_id
    { "roles" => "root_account_id", "enrollment_terms" => "root_account_id", "authentication_providers" => "account_id",
      "terms_of_services" => "account_id", "account_users" => "account_id", "account_notifications" => "account_id" }.each do |t, col|
      conn.execute("DELETE FROM public.#{t} WHERE #{col} = #{sa_id.to_i}")
    end
    conn.execute("DELETE FROM public.accounts WHERE id = #{sa_id.to_i}")
  end
  conn.execute("DELETE FROM public.settings WHERE name = 'site_admin_account_id'")
end
puts({ root: root.id, c: c.id, t: tp }.to_json)
