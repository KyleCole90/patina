# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the html-content gate 1 (sanitizer and slug
# sites). Prints one JSON line with the ids the cases use.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

# the cases run at the frozen 2026-05-04; production keeps that month's
# auditor partitions (Auditors::ActiveRecord::Partitioner)
Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end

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

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
group = course.groups.create!(name: "Group One")
group.add_user(s1)
group.add_user(teacher)

asg = course.assignments.create!(title: "A1", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
quiz = course.quizzes.create!(title: "Q1")
og_root = course.root_outcome_group
og = og_root.child_outcome_groups.create!(title: "OG", context: course)
outcome = course.created_learning_outcomes.create!(title: "LO", short_description: "LO")
og.add_outcome(outcome)

page = course.wiki_pages.create!(title: "Café Crème", body: "<p>v1</p>", user: teacher)
page.update!(body: "<p>v2</p>", title: "Second Title")
course.wiki_pages.create!(title: "Plain Page", body: "<p>x</p>", user: teacher)

ep = Eportfolio.create!(user: s1, name: "EP")
cat = ep.eportfolio_categories.create!(name: "Home")
ep.eportfolio_entries.create!(eportfolio_category: cat, name: "First", content: [{ section_type: "rich_text", content: "<p>x</p>" }])

# mt() values: markdown/HTML characters render literally; a backslash goes to Rails
root.settings[:self_enrollment] = "any"
root.save!
mt = {}
{ "mta" => "C*1_ [x](y) <b>&'\"  two  spaces", "mtb" => "C\\*b" }.each do |key, name|
  c = root.courses.create!(name:, workflow_state: "available", self_enrollment: true)
  c.enroll_teacher(teacher, enrollment_state: "active")
  sec = c.course_sections.create!(name: "Sec *#{key}*")
  invitee, invitee_p = make_user(root, "Invitee #{key}")
  mt["invitee_#{key}_p"] = invitee_p.id
  c.enroll_student(invitee, section: sec)
  PluginSetting.find_or_create_by!(name: "wimba") { |ps| ps.settings = { domain: "wimba.test" } }
  conf = c.web_conferences.create!(user: teacher, title: "Conf #{name}", conference_type: "Wimba", duration: 60, users: [teacher])
  conf.update_columns(started_at: Time.utc(2026, 5, 4, 11))
  mt["#{key}_course"] = c.id
  mt["#{key}_code"] = c.self_enrollment_code
end

puts JSON.generate(**mt.transform_keys(&:to_sym),
  root: root.id, course: course.id, group: group.id, asg: asg.id, og_root: og_root.id, og: og.id, outcome: outcome.id,
  quiz: quiz.id, page_url: page.url, page_id: page.id, ep: ep.id, cat: cat.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id, s1_id: s1.id
)
