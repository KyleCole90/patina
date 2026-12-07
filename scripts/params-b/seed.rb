# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for params-b gate 1. Prints one JSON line of ids.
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
DeveloperKey.instance_variable_set(:@special_keys, {})
t0 = Time.utc(2026, 4, 1, 12)

def make_user(root, name, sortable: nil)
  u = User.create!(name:, sortable_name: sortable, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/[^a-z0-9]+/, ".")}@example.com",
                           password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")

# s1: 12 user-generated tokens, two pairs sharing created_at (id breaks ties)
default_key = DeveloperKey.default
12.times do |i|
  at = t0 + ((i < 4) ? 0 : i).minutes
  tok = s1.access_tokens.create!(developer_key: default_key, purpose: "tok #{i}")
  tok.update_columns(created_at: at, updated_at: at)
end
# s1: 4 more logins (5 active, 1 deleted)
extra = (1..4).map do |i|
  s1.pseudonyms.create!(account: root, unique_id: "s1.alt#{i}@example.com", password: "password123", password_confirmation: "password123")
end
extra.last.destroy

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
# s1: 7 graded submissions, graded_at ties on two
asgs = (1..7).map do |i|
  a = course.assignments.create!(title: "A#{i}", points_possible: 10, workflow_state: "published")
  a.grade_student(s1, grade: i, grader: teacher)
  sub = a.submission_for_student(s1)
  sub.update_columns(graded_at: t0 + ((i < 3) ? 0 : i).hours)
  a
end

# names across scripts for collation
names = ["Zoë Ångström", "zebra", "Émile", "Ölaf", "Øystein", "Ярослав", "Алексей", "Δημήτρης", "محمد", "李小龍",
         "김민준", "Lluís l·l", "item 10", "item 9", "ITEM 2", "Æsir"]
named = names.each_with_index.map do |n, i|
  u, _p = make_user(root, "N#{i} #{n}", sortable: "#{n}, N#{i}")
  course.enroll_student(u, enrollment_state: "active")
  u
end
tools = names.first(12).map do |n|
  course.context_external_tools.create!(name: n, consumer_key: "k", shared_secret: "s", url: "http://example.com/#{n.bytes.sum}")
end

# outcomes across scripts (outcomes#list sorts by title)
names.first(8).each do |n|
  o = course.created_learning_outcomes.create!(short_description: n)
  course.root_outcome_group.add_outcome(o)
end
# a comment on s1's first submission, by the teacher
comment = asgs.first.submission_for_student(s1).add_comment(author: teacher, comment: "nice")
# more courses the teacher manages, names across scripts
course_names = ["Ärzte 10", "arzte 9", "Zoology", "Ωmega", "Биология", "数学", "course 2"]
course_names.each do |n|
  root.courses.create!(name: n, workflow_state: "available").enroll_teacher(teacher, enrollment_state: "active")
end

puts JSON.generate(
  root: root.id, admin: admin.id, admin_p: admin_p.id, teacher: teacher.id, teacher_p: teacher_p.id,
  s1: s1.id, s1_p: s1_p.id, s2: s2.id, s2_p: s2_p.id, course: course.id,
  asgs: asgs.map(&:id), named: named.map(&:id), tools: tools.map(&:id), comment: comment.id
)
