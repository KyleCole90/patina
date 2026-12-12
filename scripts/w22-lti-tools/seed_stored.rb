# Scope invalidation calls the endpoint destroy callback inside the
# developer key transaction. No ARN or SNS account is configured here.
NotificationEndpoint.insert_all!([{access_token_id: t1.id, token: "fake", arn: "test", workflow_state: "active"}])
mixed = DeveloperKey.create!(account: root, name: "Mixed", scopes: [])
bad = DeveloperKey.create!(account: root, name: "Not an array", scopes: [])
mixed.update_column(:scopes, [1, nil, true, "invalid"])
conn.exec_update("UPDATE #{DeveloperKey.quoted_table_name} SET scopes = '--- example' WHERE id = #{bad.id}")
external = DeveloperKey.create!(account: root, name: "External", is_lti_key: true, public_jwk_url: "https://example.org/jwks")
external.update_column(:client_credentials_audience, "external")
malformed = [false, "bad", 42, ["bad"], true].map do |value|
  tool = course.context_external_tools.create!(name: "Settings", url: "https://bad.example.org/#{SecureRandom.hex(4)}", consumer_key: "key", shared_secret: "secret")
  conn.execute("UPDATE #{ContextExternalTool.quoted_table_name} SET settings = #{conn.quote(value.to_yaml)} WHERE id = #{tool.id}")
  tool.id
end
puts JSON.generate(course: course.id, malformed:, sa_p: sa_p.id, external: external.id, root: root.id, key: key.id, mixed: mixed.id, bad: bad.id, admin_p: admin_p.id)
