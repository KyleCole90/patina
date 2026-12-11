# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w22-grading modules add_item cases.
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
student, student_p = make_user(root, "Student One")
course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
mod = course.context_modules.create!(name: "M1")
umod = course.context_modules.create!(name: "M2")
umod.update!(workflow_state: "unpublished")

dead_page = course.wiki_pages.create!(title: "Dead Page", body: "x")
dead_page.destroy
live_page = course.wiki_pages.create!(title: "Live Page", body: "x")

quiz = course.quizzes.create!(title: "Quiz One")
quiz.workflow_state = "available"
quiz.save!
quiz_asg = quiz.assignment || course.assignments.create!(title: "QA", submission_types: "online_quiz")
quiz.update_column(:assignment_id, quiz_asg.id) if quiz.assignment_id != quiz_asg.id

topic_asg = course.assignments.create!(title: "Graded Topic", submission_types: "discussion_topic", workflow_state: "published", points_possible: 5)
topic = topic_asg.discussion_topic || course.discussion_topics.create!(title: "Graded Topic", assignment: topic_asg)

page_asg = course.assignments.create!(title: "Page Asg", submission_types: "wiki_page", workflow_state: "unpublished")
page_for_asg = course.wiki_pages.create!(title: "Asg Page", body: "y")
page_for_asg.update_column(:assignment_id, page_asg.id)

orphan_asg = course.assignments.create!(title: "Orphan Quiz Asg", submission_types: "online_quiz", workflow_state: "published")
Quizzes::Quiz.where(assignment_id: orphan_asg.id).delete_all

# a global announcement: neither modules page renders `shared/_dashboard_messages`
AccountNotification.create!(account: root, subject: "Global", message: "Hello all", start_at: 1.day.ago, end_at: 1.day.from_now, user: teacher)

fmod = course.context_modules.create!(name: "Files")
ur = course.usage_rights.create!(use_justification: "creative_commons", legal_copyright: "(C) me", license: "cc_by")
ur_att = course.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "ur.txt", display_name: "ur.txt")
ur_att.update!(usage_rights: ur)
plain_att = course.attachments.create!(uploaded_data: StringIO.new("plain"), filename: "plain.txt", display_name: "plain.txt")
fmod.add_item(type: "attachment", id: ur_att.id)
fmod.add_item(type: "attachment", id: plain_att.id)
front = course.wiki_pages.create!(title: "Home Base", body: "front", workflow_state: "active")
front.set_as_front_page!
front_tag = fmod.add_item(type: "wiki_page", id: front.id)

puts({ front_tag: front_tag.id, root: root.id, course: course.id, mod: mod.id, umod: umod.id, teacher: teacher.id, teacher_p: teacher_p.id,
       student: student.id, student_p: student_p.id, dead_page: dead_page.id, live_page: live_page.id,
       quiz: quiz.id, quiz_asg: quiz_asg.id, topic_asg: topic_asg.id, topic: topic.id, page_asg: page_asg.id,
       orphan_asg: orphan_asg.id }.to_json)
