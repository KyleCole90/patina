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
Account.site_admin
root = Account.default
root.enable_feature!(:lti_asset_processor)
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase.tr(' ', '_')}@example.com", account: root).id]
end
course = root.courses.create!(name: "EU Course", course_code: "EU1", workflow_state: "available")
base = "http://localhost/test/mock_lti"
key = DeveloperKey.create!(account: root, name: "EU key", is_lti_key: true, public_jwk_url: "#{base}/jwks",
                           oidc_initiation_url: "#{base}/login", redirect_uris: ["#{base}/ui"],
                           scopes: ["https://purl.imsglobal.org/spec/lti/scope/eula/user"])
key.developer_key_account_bindings.first_or_create!(account: root).update!(workflow_state: "on")
mk_tool = lambda do |name, custom|
  t = course.context_external_tools.create!(name:, domain: "localhost", url: "#{base}/launch", consumer_key: "k",
                                            shared_secret: "s", developer_key: key, lti_version: "1.3")
  t.settings["custom_fields"] = { "has_expansion" => "$Canvas.user.id", "no-Expansion" => "foo" } if custom
  t.settings["message_settings"] = [{ "type" => "LtiEulaRequest", "enabled" => true, "target_link_uri" => "#{base}/ui",
                                      "custom_fields" => custom }.compact]
  t.save!
  t
end
plain = mk_tool.("EU Tool", nil)
custom = mk_tool.("EU Tool C", { "eula_k" => "v1" })
acct = root.context_external_tools.create!(name: "EU Acct", domain: "localhost", url: "#{base}/launch", consumer_key: "k",
                                           shared_secret: "s", developer_key: key, lti_version: "1.3")
acct.settings["message_settings"] = [{ "type" => "LtiEulaRequest", "enabled" => true, "target_link_uri" => "#{base}/ui" }]
acct.save!
tool11 = course.context_external_tools.create!(name: "EU 11", domain: "localhost", url: "#{base}/launch",
                                               consumer_key: "k", shared_secret: "s")
root.context_external_tools.create!(name: "EU root dom", domain: "localhost", url: "#{base}/other", consumer_key: "k2",
                                   shared_secret: "s2")
root.context_external_tools.create!(name: "EU root del", url: "#{base}/ui", consumer_key: "kd", shared_secret: "sd")
    .destroy
out = { root_id: root.id, course_id: course.id, acct: acct.id, plain: plain.id, custom: custom.id, tool11: tool11.id }
%w[s1 s2 t1 t2 o1 o2].each do |k|
  u, p = mk.("EU #{k}")
  if k.start_with?("s") then course.enroll_student(u, enrollment_state: "active")
  elsif k.start_with?("t") then course.enroll_teacher(u, enrollment_state: "active")
  end
  out["#{k}_p"] = p
  out["#{k}_id"] = u.id
end
%w[1 2].each do |n|
  sv = User.create!(name: "Test Student", preferences: { fake_student: true })
  course.enroll_user(sv, "StudentViewEnrollment", enrollment_state: "active")
  out["v#{n}_id"] = sv.id
  out["v#{n}_p"] = sv.pseudonyms.create!(unique_id: "sv#{n}@example.com", account: root).id
end
puts out.to_json
