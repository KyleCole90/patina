# frozen_string_literal: true

# Seeds a realistic world for module_json and module_item_json byte differential
# on canvas_test_<slot>.

require "json"

seed = Integer(ENV.fetch("SERIALIZER_SEED", "4242"))
srand(seed)

# Clean tables
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards roles]
conn.execute("TRUNCATE #{tables.map { |t| conn.quote_table_name(t) }.join(', ')} RESTART IDENTITY CASCADE")
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
Account.site_admin
root = Account.default
root.update!(name: "Modules Diff Root")

teacher = User.create!(name: "Prof Modules")
student1 = User.create!(name: "Student One")
student2 = User.create!(name: "Student Two")
observer = User.create!(name: "Observer One")

course = Course.create!(name: "Modules 101", account: root, root_account: root, workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec 1")
sec2 = course.course_sections.create!(name: "Sec 2")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student1, enrollment_state: "active", section: sec1)
course.enroll_student(student2, enrollment_state: "active", section: sec2)
obs_enr = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", section: sec1)
obs_enr.update!(associated_user_id: student1.id)

# Content objects of every module item type
asg_plain = course.assignments.create!(
  title: "Homework 1",
  points_possible: 20,
  due_at: 3.days.from_now.change(usec: 0),
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg_unpub = course.assignments.create!(
  title: "Draft Homework",
  points_possible: 10,
  workflow_state: "unpublished",
  submission_types: "online_text_entry"
)
asg_with_sub = course.assignments.create!(
  title: "Submitted Homework",
  points_possible: 50,
  due_at: 1.day.from_now.change(usec: 0),
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg_with_sub.submit_homework(student1, submission_type: "online_text_entry", body: "done")

wp_front = course.wiki_pages.create!(title: "Front Page", body: "<p>Welcome</p>", workflow_state: "active")
course.wiki.update!(front_page_url: wp_front.url)
wp_other = course.wiki_pages.create!(
  title: "Lesson Notes",
  body: "<p>Notes</p>",
  workflow_state: "active",
  unlock_at: 2.days.ago.change(usec: 0)
)
wp_unpub = course.wiki_pages.create!(title: "Draft Page", body: "<p>Draft</p>", workflow_state: "unpublished")

att_ok = course.attachments.create!(
  display_name: "syllabus.txt",
  filename: "syllabus.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("hello syllabus"),
  file_state: "available"
)
att_locked = course.attachments.create!(
  display_name: "locked.txt",
  filename: "locked.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("locked content"),
  file_state: "available",
  locked: true
)

disc = course.discussion_topics.create!(title: "Week 1 Discussion", message: "Discuss", workflow_state: "active")
quiz = course.quizzes.create!(title: "Quiz 1", workflow_state: "published", points_possible: 15)

tool = course.context_external_tools.create!(
  name: "Sample Tool",
  domain: "tool.example.com",
  url: "https://tool.example.com/launch",
  consumer_key: "key",
  shared_secret: "secret"
)

# Module 1: active with mixed items, completion requirements, progression
m1 = course.context_modules.create!(
  name: "Week 1: Intro",
  position: 1,
  require_sequential_progress: true,
  workflow_state: "active"
)
t_sub = m1.add_item(type: "sub_header", title: "Readings")
t_sub.publish!
t_asg = m1.add_item(type: "assignment", id: asg_plain.id, indent: 1)
t_asg_sub = m1.add_item(type: "assignment", id: asg_with_sub.id, indent: 1)
t_asg_unpub = m1.add_item(type: "assignment", id: asg_unpub.id)
t_wp_front = m1.add_item(type: "wiki_page", id: wp_front.id)
t_wp_other = m1.add_item(type: "wiki_page", id: wp_other.id)
t_wp_unpub = m1.add_item(type: "wiki_page", id: wp_unpub.id)
t_att = m1.add_item(type: "attachment", id: att_ok.id)
t_att_locked = m1.add_item(type: "attachment", id: att_locked.id)
t_ext_url = m1.add_item(type: "external_url", title: "Example Site", url: "https://example.org/docs", new_tab: true)
t_ext_url.publish!
t_tool = m1.add_item(type: "context_external_tool", id: tool.id, title: "Launch Tool", url: "https://tool.example.com/launch", new_tab: false)
t_tool.publish!
t_disc = m1.add_item(type: "discussion_topic", id: disc.id)
t_quiz = m1.add_item(type: "quiz", id: quiz.id)

m1.completion_requirements = [
  { id: t_asg.id, type: "min_score", min_score: 12 },
  { id: t_wp_other.id, type: "must_view" },
  { id: t_ext_url.id, type: "must_mark_done" }
]
m1.save!

prog1 = m1.evaluate_for(student1)
prog1.requirements_met = [{ id: t_wp_other.id, type: "must_view" }]
prog1.workflow_state = "started"
prog1.save!

# Module 2: active with prerequisite m1, unlock_at in future, publish_final_grade, requirement_count=1
m2 = course.context_modules.create!(
  name: "Week 2: Advanced",
  position: 2,
  unlock_at: 5.days.from_now.change(usec: 0),
  publish_final_grade: true,
  requirement_count: 1,
  workflow_state: "active"
)
m2.prerequisites = "module_#{m1.id}"
m2.save!
t2_sub = m2.add_item(type: "sub_header", title: "Part 2")
t2_sub.publish!
t2_url = m2.add_item(type: "external_url", title: "Spec Link", url: "https://example.org/spec", new_tab: false)
t2_url.publish!
m2.completion_requirements = [{ id: t2_url.id, type: "must_view" }]
m2.save!
prog2 = m2.evaluate_for(student1)

# Module 3: unpublished
m3 = course.context_modules.create!(name: "Week 3: Draft", position: 3, workflow_state: "unpublished")
m3.add_item(type: "sub_header", title: "Coming Soon")

# Add estimated durations on two items
EstimatedDuration.create!(assignment_id: asg_plain.id, duration: ActiveSupport::Duration.build(1800), root_account_id: root.id)
EstimatedDuration.create!(content_tag_id: t_ext_url.id, duration: ActiveSupport::Duration.build(600), root_account_id: root.id)

summary = {
  users: [teacher.id, student1.id, student2.id, observer.id],
  courses: [course.id],
  modules: [m1.id, m2.id, m3.id],
  tags: ContentTag.where(context_module_id: [m1.id, m2.id, m3.id]).order(:id).pluck(:id),
  progressions: { m1.id.to_s => prog1.id, m2.id.to_s => prog2.id }
}
puts summary.to_json
