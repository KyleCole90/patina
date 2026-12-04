# frozen_string_literal: true

# Gate 1 seed for group category validations and categories without a context.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})


def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
sub = root.sub_accounts.create!(name: "Sub")
c1 = root.courses.create!(name: "C1", workflow_state: "available")
c2 = sub.courses.create!(name: "C2", workflow_state: "available")
out = { root: root.id, teacher_p: teacher_p.id }
[[c1, "c1"], [c2, "c2"]].each do |c, key|
  c.enroll_teacher(teacher, enrollment_state: "active")
  ev = c.calendar_events.create!(title: "E", description: "<p>Hello <b>there</b></p>", start_at: Time.utc(2026, 5, 1, 10), end_at: Time.utc(2026, 5, 1, 11))
  plain = c.calendar_events.create!(title: "P", description: "plain words", start_at: Time.utc(2026, 5, 2, 10), end_at: Time.utc(2026, 5, 2, 11))
  q = c.quizzes.create!(title: "Q", description: "<div>Quiz <i>desc</i></div>")
  out[key] = c.id
  out["#{key}_ev"] = ev.id
  out["#{key}_plain"] = plain.id
  out["#{key}_q"] = q.id
end
parent = BrandConfig.create!(variables: { "ic-brand-primary" => "#123456" }, mobile_css_overrides: "https://cdn.example.com/parent.css")
bc = BrandConfig.create!(variables: { "ic-brand-primary" => "#654321" }, parent_md5: parent.md5,
                         mobile_css_overrides: "https://cdn.example.com/m.css", mobile_js_overrides: "https://cdn.example.com/m.js?a=1&b=\"2\"")
root.update!(brand_config_md5: bc.md5)
out[:token] = teacher.access_tokens.create!(purpose: "gate").full_token
puts out.to_json
