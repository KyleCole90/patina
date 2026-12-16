# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the w17 rows-locale gate 1: users, courses and
# root accounts with and without locales. Prints one JSON line of ids.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
root_en = Account.create!(name: "Root EN", default_locale: "en", default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(account, name, locale: nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account:, unique_id: "#{name.downcase.tr(" ", ".")}@example.com",
                           password: "password123", password_confirmation: "password123")
  [u, p]
end

out = { root: root.id, root_en: root_en.id }
courses = {
  "c" => Course.create!(account: root, name: "Plain", workflow_state: "available"),
  "c_en" => Course.create!(account: root, name: "Course EN", locale: "en", workflow_state: "available"),
  "c_is" => Course.create!(account: root, name: "Course IS", locale: "is", workflow_state: "available"),
  "c2" => Course.create!(account: root_en, name: "Root EN course", workflow_state: "available"),
}
courses.each { |k, c| out[k.to_sym] = c.id }
users = { "t" => nil, "t_en" => "en", "t_es" => "es", "t2" => nil }
users.each do |k, loc|
  u, p = make_user((k == "t2") ? root_en : root, "Teacher #{k}", locale: loc)
  out[:"#{k}_id"] = u.id
  out[:"#{k}_p"] = p.id
end
%w[c c_en c_is].each do |ck|
  %w[t t_en t_es].each do |uk|
    courses[ck].enroll_teacher(User.find(out[:"#{uk}_id"]), enrollment_state: "active")
  end
end
courses["c2"].enroll_teacher(User.find(out[:t2_id]), enrollment_state: "active")
s, st = make_user(root, "Student")
courses["c"].enroll_student(s, enrollment_state: "active")
out[:s_id] = s.id
out[:s_p] = st.id
courses.each_value do |c|
  m = c.context_modules.create!(name: "Mod")
  out[:"m_#{c.id}"] = m.id
  out[:"sec_#{c.id}"] = c.default_section.id
  c.wiki_pages.create!(title: "Page one", body: "hi")
end
admin, admin_p = make_user(root, "Admin")
root.account_users.create!(user: admin)
out[:a_id] = admin.id
out[:a_p] = admin_p.id
if ARGV.include?("localized")
  root.manually_created_courses_account
  root.enable_feature!(:modules_perf)
  course = courses.fetch("c")
  course.update!(enable_course_paces: true)
  out[:pace] = course.course_paces.create!(workflow_state: "active").id
  admin.update!(locale: "es")
  root_en.update!(default_locale: "fr")
end
puts out.to_json
