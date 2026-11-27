# frozen_string_literal: true
# Seeds courses/users/topics/pages/attachments for Wave 11 quick-wins parity checks (slot 10):
# - discussion_topics#edit/#new sis_settings
# - CanvasSanitize on wiki_pages_api, discussion_topics#create/#update, discussion_entries#update
# - discussion_topic#update attachment publish sync
# - wiki_pages#show missing wiki & non-existent / deleted page redirect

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
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
root.enable_feature!(:new_sis_integrations)
root.enable_feature!(:post_grades)
root.settings = root.settings.merge(
  sis_syncing: { value: true, locked: false },
  sis_assignment_name_length: { value: true, locked: false },
  sis_assignment_name_length_input: { value: 42, locked: false },
  sis_require_assignment_due_date: { value: true, locked: false },
  sis_default_grade_export: { value: true, locked: false },
  sis_name: "PowerSchool"
)
root.save!

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "QuickWinsCourse", account: root, workflow_state: "available")
no_wiki_course = Course.create!(name: "NoWikiCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
student2, s2_ps = make_user(root, "student2")
outsider, o_ps = make_user(root, "outsider")
[course, no_wiki_course].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_student(student2, enrollment_state: "active")
end

topic = nil
att_topic = nil
hidden_att_topic = nil
entry = nil
page = nil
deleted_page = nil
asg_page = nil
da_asg_page = nil
Timecop.freeze(now) do
  topic = course.discussion_topics.create!(title: "SisTopic", message: "<p>init</p>", user: teacher)
  entry = topic.reply_from(user: teacher, text: "initial reply")

  att = Attachment.create!(
    context: course,
    display_name: "doc.txt",
    filename: "doc.txt",
    content_type: "text/plain",
    uploaded_data: StringIO.new("hello"),
    file_state: "available",
    locked: false
  )
  att_topic = course.discussion_topics.create!(title: "AttTopic", message: "with att", user: teacher, attachment: att, workflow_state: "active")

  hidden_att = Attachment.create!(
    context: course,
    display_name: "hid.txt",
    filename: "hid.txt",
    content_type: "text/plain",
    uploaded_data: StringIO.new("hidden"),
    file_state: "hidden",
    locked: false
  )
  hidden_att_topic = course.discussion_topics.create!(title: "HidAttTopic", message: "with hid att", user: teacher, attachment: hidden_att, workflow_state: "active")

  page = course.wiki_pages.create!(title: "Existing Page", body: "<p>hello</p>", workflow_state: "active")
  deleted_page = course.wiki_pages.create!(title: "Deleted Page", body: "<p>bye</p>", workflow_state: "active")
  deleted_page.destroy

  # Linked assignment wiki page (visible to all) + DA-restricted linked assignment page (only student)
  asg1 = course.assignments.create!(title: "PageAsg1", submission_types: "wiki_page", workflow_state: "published")
  asg_page = course.wiki_pages.create!(title: "Linked Asg Page", body: "<p>linked</p>", workflow_state: "active", assignment: asg1)

  asg2 = course.assignments.create!(title: "PageAsg2", submission_types: "wiki_page", workflow_state: "published", only_visible_to_overrides: true)
  ov = asg2.assignment_overrides.create!(set_type: "ADHOC")
  ov.assignment_override_students.create!(user: student)
  da_asg_page = course.wiki_pages.create!(title: "Restricted Asg Page", body: "<p>restricted</p>", workflow_state: "active", assignment: asg2)
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  no_wiki_course_id: no_wiki_course.id,
  topic_id: topic.id,
  att_topic_id: att_topic.id,
  att_id: att_topic.attachment_id,
  hidden_att_topic_id: hidden_att_topic.id,
  hidden_att_id: hidden_att_topic.attachment_id,
  entry_id: entry.id,
  page_url: page.url,
  deleted_page_url: deleted_page.url,
  asg_page_url: asg_page.url,
  da_asg_page_url: da_asg_page.url,
  teacher: t_ps,
  student: s_ps,
  student2: s2_ps,
  outsider: o_ps
)
