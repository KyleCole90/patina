# frozen_string_literal: true

# Seeds canvas_test_<SLOT> with a rich Course Pacing world for Gate 1 HTTP parity
# (reads, HTML page ENV diff, compress_dates, and writes).
require "json"

def wipe_db!
  conn = ActiveRecord::Base.connection
  tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
  non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
  conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(', ')} RESTART IDENTITY CASCADE") unless non_empty.empty?
end

wipe_db!
Rails.cache.clear
Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root = Account.create!(name: "Pacing Root", workflow_state: "active", default_time_zone: "UTC") if root.nil? || root.id == site_admin.id
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
dev_key = DeveloperKey.default

# Users + pseudonyms + access tokens
def make_user(root, dev_key, name, sortable_name, email)
  u = User.create!(name: name, sortable_name: sortable_name, short_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: email, password: "password123", password_confirmation: "password123", workflow_state: "active")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "pacing-diff", root_account: root, developer_key: dev_key)
  { user: u, pseudonym: p, token: tok.full_token }
end

teacher = make_user(root, dev_key, "Teacher One", "One, Teacher", "teacher@example.com")
student1 = make_user(root, dev_key, "Jessi Jenkins", "Jenkins, Jessi", "jessi@example.com")
student2 = make_user(root, dev_key, "Mary Seim", "Seim, Mary", "mary@example.com")
student3 = make_user(root, dev_key, "Alex Adams", "Adams, Alex", "alex@example.com")

term = root.enrollment_terms.create!(name: "Default Term", workflow_state: "active")

# Course 1: published primary pace, section pace, student pace, blackout dates, calendar event blackout, missing/late subs
c1 = root.courses.create!(
  name: "Paced Course 1",
  course_code: "PC101",
  workflow_state: "available",
  enrollment_term: term,
  enable_course_paces: true,
  start_at: Time.utc(2026, 5, 4, 0, 0, 0),
  conclude_at: Time.utc(2026, 6, 4, 0, 0, 0),
  restrict_enrollments_to_course_dates: true
)
sec1_default = c1.course_sections.create!(name: "Paced Course 1", workflow_state: "active")
sec1_a = c1.course_sections.create!(name: "Alpha Section", workflow_state: "active", start_at: Time.utc(2026, 5, 5), end_at: Time.utc(2026, 6, 1))
sec1_b = c1.course_sections.create!(name: "Beta Section", workflow_state: "active")
sec1_empty = c1.course_sections.create!(name: "Empty Section", workflow_state: "active")
12.times { |i| c1.course_sections.create!(name: "Extra Section #{format('%02d', i)}", workflow_state: "active") }

c1.enroll_user(teacher[:user], "TeacherEnrollment", enrollment_state: "active", course_section: sec1_default)
enr1 = c1.enroll_user(student1[:user], "StudentEnrollment", enrollment_state: "active", course_section: sec1_default)
enr2 = c1.enroll_user(student2[:user], "StudentEnrollment", enrollment_state: "active", course_section: sec1_a)
enr3 = c1.enroll_user(student3[:user], "StudentEnrollment", enrollment_state: "active", course_section: sec1_b)

mod1 = c1.context_modules.create!(name: "Module 1", workflow_state: "active", position: 1)
mod2 = c1.context_modules.create!(name: "Module 2", workflow_state: "active", position: 2)

a1 = c1.assignments.create!(title: "Assignment 1", points_possible: 10.0, workflow_state: "published", submission_types: "online_text_entry")
a2 = c1.assignments.create!(title: "Assignment 2", points_possible: 12.5, workflow_state: "unpublished", submission_types: "online_text_entry")
a3 = c1.assignments.create!(title: "Discussion 1", points_possible: 5.0, workflow_state: "published", submission_types: "discussion_topic")
dt1 = c1.discussion_topics.create!(user: teacher[:user], title: "Discussion 1", message: "hello", assignment: a3, workflow_state: "active")
page1 = c1.wiki_pages.create!(title: "Plain Page", workflow_state: "active")

tag1 = mod1.add_item(id: a1.id, type: "assignment")
tag2 = mod1.add_item(id: dt1.id, type: "discussion_topic")
tag3 = mod2.add_item(id: a2.id, type: "assignment")
mod2.add_item(id: page1.id, type: "wiki_page")
mod2.add_item(type: "sub_header", title: "Header")

# Mark student1 missing on a1, late on a3
sub1 = a1.submissions.find_or_create_by!(user: student1[:user])
sub1.update_columns(late_policy_status: "missing", excused: false, custom_grade_status_id: nil)
sub2 = a3.submissions.find_or_create_by!(user: student1[:user])
sub2.update_columns(late_policy_status: "late", excused: false, custom_grade_status_id: nil)

primary_pace = c1.course_paces.create!(
  workflow_state: "active",
  published_at: Time.utc(2026, 5, 1, 10, 0, 0),
  end_date: Date.new(2026, 5, 25),
  hard_end_dates: true,
  exclude_weekends: true,
  selected_days_to_skip: %w[sat sun]
)
primary_pace.course_pace_module_items.create!(module_item: tag1, duration: 2)
primary_pace.course_pace_module_items.create!(module_item: tag2, duration: 3)
primary_pace.course_pace_module_items.create!(module_item: tag3, duration: 4)

sec_pace = c1.course_paces.create!(
  course_section: sec1_a,
  workflow_state: "active",
  published_at: Time.utc(2026, 5, 2, 11, 0, 0),
  exclude_weekends: false,
  selected_days_to_skip: []
)
sec_pace.course_pace_module_items.create!(module_item: tag1, duration: 1)
sec_pace.course_pace_module_items.create!(module_item: tag2, duration: 1)
sec_pace.course_pace_module_items.create!(module_item: tag3, duration: 1)

empty_sec_pace = c1.course_paces.create!(
  course_section: sec1_empty,
  workflow_state: "active",
  published_at: Time.utc(2026, 5, 2, 12, 0, 0)
)
empty_sec_pace.course_pace_module_items.create!(module_item: tag1, duration: 1)

user_pace = c1.course_paces.create!(
  user: student1[:user],
  workflow_state: "active",
  published_at: Time.utc(2026, 5, 3, 12, 0, 0)
)
user_pace.course_pace_module_items.create!(module_item: tag1, duration: 5)
user_pace.course_pace_module_items.create!(module_item: tag2, duration: 2)

bd1 = c1.blackout_dates.create!(event_title: "Spring Break", start_date: Date.new(2026, 5, 6), end_date: Date.new(2026, 5, 7))
CalendarEvent.create!(
  title: "School Holiday",
  start_at: Time.utc(2026, 5, 11, 0, 0, 0),
  end_at: Time.utc(2026, 5, 11, 23, 59, 0),
  context: c1,
  blackout_date: true,
  workflow_state: "active"
)

# Course 2: pacing enabled, NO pace yet (unsaved default pace), plus a draft pace course (c3) and disabled pacing course (c4)
c2 = root.courses.create!(
  name: "Unpaced New Course",
  course_code: "PC102",
  workflow_state: "available",
  enrollment_term: term,
  enable_course_paces: true,
  start_at: Time.utc(2026, 5, 4, 0, 0, 0),
  conclude_at: Time.utc(2026, 5, 14, 0, 0, 0),
  restrict_enrollments_to_course_dates: true
)
c2_sec = c2.course_sections.create!(name: "Unpaced Sec", workflow_state: "active")
c2.enroll_user(teacher[:user], "TeacherEnrollment", enrollment_state: "active", course_section: c2_sec)
c2_enr = c2.enroll_user(student1[:user], "StudentEnrollment", enrollment_state: "active", course_section: c2_sec)
c2_mod = c2.context_modules.create!(name: "New Mod", workflow_state: "active", position: 1)
c2_a1 = c2.assignments.create!(title: "New A1", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
c2_a2 = c2.assignments.create!(title: "New A2", points_possible: 20, workflow_state: "published", submission_types: "online_text_entry")
c2_t1 = c2_mod.add_item(id: c2_a1.id, type: "assignment")
c2_t2 = c2_mod.add_item(id: c2_a2.id, type: "assignment")

c3_disabled = root.courses.create!(
  name: "No Pacing Course",
  course_code: "PC103",
  workflow_state: "available",
  enrollment_term: term,
  enable_course_paces: false
)
c3_disabled.enroll_user(teacher[:user], "TeacherEnrollment", enrollment_state: "active")

# Course 4: draft pace for testing course_paces#update in draft state
c4_draft = root.courses.create!(
  name: "Draft Paced Course",
  course_code: "PC104",
  workflow_state: "available",
  enrollment_term: term,
  enable_course_paces: true,
  start_at: Time.utc(2026, 5, 4, 0, 0, 0),
  conclude_at: Time.utc(2026, 5, 24, 0, 0, 0),
  restrict_enrollments_to_course_dates: true
)
c4_sec = c4_draft.course_sections.create!(name: "Draft Sec", workflow_state: "active")
c4_draft.enroll_user(teacher[:user], "TeacherEnrollment", enrollment_state: "active", course_section: c4_sec)
c4_mod = c4_draft.context_modules.create!(name: "Draft Mod", workflow_state: "active", position: 1)
c4_a1 = c4_draft.assignments.create!(title: "Draft A1", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
c4_a2 = c4_draft.assignments.create!(title: "Draft A2", points_possible: 15, workflow_state: "published", submission_types: "online_text_entry")
c4_t1 = c4_mod.add_item(id: c4_a1.id, type: "assignment")
c4_t2 = c4_mod.add_item(id: c4_a2.id, type: "assignment")
c4_draft_pace = c4_draft.course_paces.create!(
  workflow_state: "unpublished",
  exclude_weekends: true,
  selected_days_to_skip: %w[sat sun]
)
c4_pi1 = c4_draft_pace.course_pace_module_items.create!(module_item: c4_t1, duration: 2)
c4_pi2 = c4_draft_pace.course_pace_module_items.create!(module_item: c4_t2, duration: 3)

# Enable status labels and draft state flags for testing
root.enable_feature!(:course_pace_pacing_status_labels)
root.enable_feature!(:course_pace_draft_state)

puts JSON.generate({
  root_id: root.id,
  teacher_token: teacher[:token],
  teacher_pseudonym_id: teacher[:pseudonym].id,
  student_token: student1[:token],
  student_pseudonym_id: student1[:pseudonym].id,
  c1: c1.id,
  c1_sec_default: sec1_default.id,
  c1_sec_a: sec1_a.id,
  c1_sec_b: sec1_b.id,
  c1_sec_empty: sec1_empty.id,
  c1_enr1: enr1.id,
  c1_enr2: enr2.id,
  c1_enr3: enr3.id,
  c1_tag1: tag1.id,
  c1_tag2: tag2.id,
  c1_tag3: tag3.id,
  c1_primary_pace: primary_pace.id,
  c1_sec_pace: sec_pace.id,
  c1_empty_sec_pace: empty_sec_pace.id,
  c1_user_pace: user_pace.id,
  c1_bd1: bd1.id,
  c2: c2.id,
  c2_sec: c2_sec.id,
  c2_enr: c2_enr.id,
  c2_t1: c2_t1.id,
  c2_t2: c2_t2.id,
  c3_disabled: c3_disabled.id,
  c4_draft: c4_draft.id,
  c4_draft_pace: c4_draft_pace.id,
  c4_t1: c4_t1.id,
  c4_t2: c4_t2.id,
  c4_pi1: c4_pi1.id,
  c4_pi2: c4_pi2.id,
})
