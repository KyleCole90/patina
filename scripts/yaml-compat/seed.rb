# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for yaml-compat gate 1: a course with a module
# whose completion requirements and prerequisites are stored YAML, and a
# student's progression. YAML_BAD plants YAML in those columns:
#   disallowed - a class SafeYAML doesn't permit (Psych::DisallowedClass)
#   unmodeled  - an explicitly tagged integer
#   guards     - Oak, masquerade, submission, and YAML converter fixtures
# Prints one JSON line of ids.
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
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")

course = root.courses.create!(name: "Yaml", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

a1 = course.assignments.create!(title: "A1", workflow_state: "published", points_possible: 10)
page = course.wiki_pages.create!(title: "P1", body: "hi")
m0 = course.context_modules.create!(name: "M0")
m1 = course.context_modules.create!(name: "M1")
t_a1 = m1.add_item(type: "assignment", id: a1.id)
t_p = m1.add_item(type: "wiki_page", id: page.id)
m1.update!(prerequisites: [{ id: m0.id, type: "context_module", name: "M0" }],
           completion_requirements: [{ id: t_a1.id, type: "min_score", min_score: 5 },
                                     { id: t_p.id, type: "must_view" }])
m1.evaluate_for(s1)

if ENV["YAML_BAD"] == "guards"
  root.enable_feature!(:oak_for_admins)
  root.enable_feature!(:oak_for_teachers)
  admin, admin_p = make_user(root, "Oak Admin")
  AccountUser.create!(account: root, user: admin)
  a1.update!(submission_types: "online_text_entry")
  a1.submit_homework(s1, submission_type: "online_text_entry", body: "test")
  a1.grade_student(s1, grade: "8", grader: teacher)
  sub = a1.submissions.find_by!(user: s1)
  sub.update_columns(resource_link_lookup_uuid: SecureRandom.uuid, posted_at: Time.current)
  conn.execute("UPDATE #{Assignment.quoted_table_name} SET settings = '{}'::jsonb WHERE id = #{a1.id}")
  raw = <<~YAML
    ---
    :microsoft_sync_tenant:
      ? [a, 1, {a: yes}]
      : !!binary Zg
      :num: !!int '012'
      :obj: !ruby/object:ActiveSupport::TimeWithZone
        zone: !ruby/object:ActiveSupport::TimeZone
          name: UTC
        utc: 2023-01-01 00:00:00 Z
  YAML
  conn.execute("UPDATE #{Account.quoted_table_name} SET settings = #{conn.quote(raw)} WHERE id = #{root.id}")
end

if ENV["YAML_BAD"] == "converters"
  # values the old local yaml_to_json copies fell back on
  Time.zone = "America/Denver"
  course.settings = course.settings.merge(timetable_data: {
    "all" => { weekdays: "Mon,Wed", start_time: "11:30 am", end_time: "12:30 pm",
               course_start_at: Time.zone.local(2026, 5, 1, 9), course_end_at: Time.zone.local(2026, 6, 1, 9) }
  })
  course.save!
  Time.zone = "UTC"
  # `settings=` stringifies values, so write the YAML a raw row could hold
  raw = Psych.dump({ microsoft_sync_tenant: { 1 => Date.new(2025, 1, 2), nil => 1.5, "b" => BigDecimal("2.5"), "t" => Time.utc(2025, 1, 2, 3, 4, 5) } })
  conn.execute("UPDATE #{Account.quoted_table_name} SET settings = #{conn.quote(raw)} WHERE id = #{root.id}")
  AccountUser.create!(account: root, user: teacher)
end

bad = { "disallowed" => "--- !ruby/object:Foo\na: 1\n", "unmodeled" => "--- !!int '12'\n" }[ENV["YAML_BAD"]]
if bad
  q = conn.quote(bad)
  conn.execute("UPDATE #{ContextModule.quoted_table_name} SET completion_requirements = #{q}, prerequisites = #{q} WHERE id = #{m1.id}")
  conn.execute("UPDATE #{ContextModuleProgression.quoted_table_name} SET requirements_met = #{q}, incomplete_requirements = #{q} WHERE context_module_id = #{m1.id}")
end

puts({ admin_p: admin_p&.id, sid: sub&.id, root: root.id, course: course.id, m0: m0.id, m1: m1.id, t_a1: t_a1.id, t_p: t_p.id, a1: a1.id,
       page_url: page.url, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id, s1: s1.id }.to_json)
