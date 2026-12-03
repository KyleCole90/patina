# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for modules-a gate 1: a course with course paces
# enabled and one published pace. Prints one JSON line of ids.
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

course = root.courses.create!(name: "Paced", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.update!(enable_course_paces: ENV["PACES"] != "0")

a1 = course.assignments.create!(title: "A1", workflow_state: "published", points_possible: 10)
a2 = course.assignments.create!(title: "A2", workflow_state: "published", points_possible: 10)
a3 = course.assignments.create!(title: "A3", workflow_state: "published", points_possible: 10)
a2.assignment_overrides.create!(set: course.default_section, due_at: 2.days.from_now)
page = course.wiki_pages.create!(title: "Page One", body: "x", workflow_state: "active")
page2 = course.wiki_pages.create!(title: "Page Two", body: "y", workflow_state: "active")
topic = course.discussion_topics.create!(title: "Topic", message: "m", workflow_state: "active")

pace = course.course_paces.create!(workflow_state: "active", published_at: Time.now.utc)

m1 = course.context_modules.create!(name: "M1", workflow_state: "active")
t_a1 = m1.add_item(type: "assignment", id: a1.id)
t_p1 = m1.add_item(type: "wiki_page", id: page.id)
t_d1 = m1.add_item(type: "discussion_topic", id: topic.id)
t_sh = m1.add_item(type: "context_module_sub_header", title: "Header")
m2 = course.context_modules.create!(name: "M2", workflow_state: "active")
t_a2 = m2.add_item(type: "assignment", id: a2.id)
m3 = course.context_modules.create!(name: "M3", workflow_state: "active")
# every item has its pace row, as after a publish
[t_a1, t_a2].each { |t| pace.course_pace_module_items.find_or_create_by!(module_item_id: t.id) }
Progress.delete_all
Delayed::Job.delete_all

puts({
  root: root.id, course: course.id, pace: pace.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  m1: m1.id, m2: m2.id, m3: m3.id,
  a1: a1.id, a2: a2.id, a3: a3.id, page2_url: page2.url,
  t_a1: t_a1.id, t_p1: t_p1.id, t_d1: t_d1.id, t_sh: t_sh.id, t_a2: t_a2.id,
}.to_json)
