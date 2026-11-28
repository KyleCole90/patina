# Runs under `rails runner` (test env) for http_diff_originality_attempt.py.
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
course = Course.create!(name: "PA Course", course_code: "PA1", account: root, workflow_state: "available")
student = User.create!(name: "PA Student")
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
other = User.create!(name: "PA Other")
course.enroll_user(other, "StudentEnrollment", enrollment_state: "active")
pf = Lti::ProductFamily.create!(vendor_code: "v1", product_code: "p1", vendor_name: "V", root_account: root)
rsp = IMS::LTI::Models::RestServiceProfile.new(service: "http://example.com/endpoint#vnd.Canvas.Assignment", action: %w[get])
ims_tp = IMS::LTI::Models::ToolProxy.new
ims_tp.security_contract = IMS::LTI::Models::SecurityContract.new(tool_service: rsp)
tp = Lti::ToolProxy.create!(context: root, guid: SecureRandom.uuid, shared_secret: "abc", product_family: pf,
                            product_version: "1", workflow_state: "active", raw_data: ims_tp.as_json, lti_version: "1")
Lti::ToolProxyBinding.create!(context: root, tool_proxy: tp, enabled: true)
rh = Lti::ResourceHandler.create!(tool_proxy: tp, name: "PA", resource_type_code: "pa")
Lti::MessageHandler.create!(resource_handler: rh, message_type: "basic-lti-launch-request", launch_path: "http://example.com/pa")
mk = lambda do |title|
  a = course.assignments.create!(title:, submission_types: "online_text_entry", points_possible: 10, workflow_state: "published", due_at: 2.days.from_now.change(usec: 0))
  AssignmentConfigurationToolLookup.create!(assignment: a, context_type: "Account", tool_type: "Lti::MessageHandler",
                                            tool_vendor_code: pf.vendor_code, tool_product_code: pf.product_code, tool_resource_type_code: rh.resource_type_code)
  a
end
adhoc = mk.("PA Adhoc")
o = adhoc.assignment_overrides.create!(set_type: "ADHOC", due_at: 5.days.from_now.change(usec: 0), due_at_overridden: true)
o.assignment_override_students.create!(user: student)
nodue = mk.("PA Adhoc No Due")
o2 = nodue.assignment_overrides.create!(set_type: "ADHOC", due_at: nil, due_at_overridden: true)
o2.assignment_override_students.create!(user: student)
o3 = nodue.assignment_overrides.create!(set_type: "ADHOC", due_at: 9.days.from_now.change(usec: 0), due_at_overridden: true)
o3.assignment_override_students.create!(user: other)
section = mk.("PA Section")
section.assignment_overrides.create!(set: course.default_section, due_at: 7.days.from_now.change(usec: 0), due_at_overridden: true)
plain = mk.("PA Plain")
jwt = Lti::OAuth2::AccessToken.create_jwt(aud: ["www.example.com"], sub: tp.guid).to_s
puts({ root_id: root.id, student: student.id, other: other.id, asgs: [adhoc.id, nodue.id, section.id, plain.id], jwt: }.to_json)
