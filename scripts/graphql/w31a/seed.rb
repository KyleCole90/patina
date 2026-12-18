# frozen_string_literal: true

# w31 graphql-audit-a fixtures: the w30 seed plus the rows the discussion,
# inbox, notification, module, page, file and announcement documents read
# (observer, TA, conversations, pages, files, a quiz, a tool, more module
# items, account notifications). Writes the ids as JSON to ARGV[0].
require "json"
load File.join(__dir__, "../w30/seed.rb")
ids = JSON.parse(File.read(ARGV[0]))
root = Account.default
course = Course.find(ids["course"])
teacher = User.find(ids["teacher_id"])
student = User.find(ids["student_id"])
student2 = User.find(ids["student2_id"])
tag = ids["tag"]
mk = lambda do |name|
  u = User.create!(name: "W31 #{name}", sortable_name: "#{name}, W31")
  p = u.pseudonyms.create!(unique_id: "w31_#{name.downcase}_#{tag}", account: root)
  u.communication_channels.create!(path: "w31_#{name.downcase}_#{tag}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  [u, p]
end
observer, obp = mk.call("Observer")
ta, tap = mk.call("TA")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
UserObservationLink.create_or_restore(observer:, student:, root_account: root)
course.enroll_ta(ta, enrollment_state: "active")

# a second course the student and teacher share, and a concluded one
course2 = Course.create!(name: "W31 two #{tag}", course_code: "W31B", account: root, workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")
course2.enroll_student(student, enrollment_state: "active")

# more discussion state: a deleted entry, a reply chain, read state, rating
topic = DiscussionTopic.find(ids["topic"])
e1 = DiscussionEntry.find(ids["entry1"])
r1 = topic.discussion_entries.create!(message: "<p>teacher reply</p>", user: teacher, parent_entry: e1)
r2 = topic.discussion_entries.create!(message: "<p>deep reply</p>", user: student2, parent_entry: r1)
del = topic.discussion_entries.create!(message: "<p>to delete</p>", user: student2)
del.destroy
e1.change_read_state("read", teacher)
topic.update!(allow_rating: true)
gtopic = DiscussionTopic.find(ids["graded_topic"])
# The w30 graded topic shares its assignment with the topic the assignment auto-created,
# so graded write cases use this clean one (assignment.discussion_topic == gwtopic).
gwa = course.assignments.create!(title: "w31 graded write", points_possible: 5,
                                 submission_types: "discussion_topic", workflow_state: "published")
gwtopic = gwa.reload.discussion_topic
gwtopic.update!(message: "<p>gw</p>", user: teacher)
ann2 = course.announcements.create!(title: "w31 ann read", message: "<p>r</p>", user: teacher)
ann2.change_read_state("read", student)
gc = course.group_categories.first
gtop = course.discussion_topics.create!(title: "w31 group topic", message: "<p>gt</p>", user: teacher, group_category: gc)

# pages, files, a quiz, an external tool
page = course.wiki_pages.create!(title: "w31 page", body: "<p>page</p>", workflow_state: "active")
page2 = course.wiki_pages.create!(title: "w31 draft page", body: "<p>d</p>", workflow_state: "unpublished")
folder = Folder.root_folders(course).first
sub = folder.sub_folders.create!(name: "w31 folder", context: course)
file = Attachment.create!(context: course, folder: sub, filename: "w31.txt", display_name: "w31.txt",
                          uploaded_data: StringIO.new("w31 file"), content_type: "text/plain")
quiz = course.quizzes.create!(title: "w31 quiz", workflow_state: "available", quiz_type: "assignment", points_possible: 2)
quiz.publish!
tool = course.context_external_tools.create!(name: "w31 tool", url: "http://tool.invalid/launch", consumer_key: "k", shared_secret: "s")

# a second module with every item kind and a prerequisite
mod = ContextModule.find(ids["module"])
mod2 = course.context_modules.create!(name: "w31 module two")
mod2.prerequisites = [{ id: mod.id, type: "context_module", name: mod.name }]
mod2.save!
items = [
  mod2.add_item(type: "wiki_page", id: page.id),
  mod2.add_item(type: "attachment", id: file.id),
  mod2.add_item(type: "quiz", id: quiz.id),
  mod2.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "w31 tool item"),
  mod2.add_item(type: "context_module_sub_header", title: "w31 header"),
  mod2.add_item(type: "external_url", url: "http://example.invalid/x", title: "w31 link")
]
mod3 = course.context_modules.create!(name: "w31 unpublished module", workflow_state: "unpublished")
mod3.add_item(type: "wiki_page", id: page2.id)

# inbox: a conversation teacher -> student, a reply, a group conversation, labels
conv = Conversation.initiate([teacher, student], false, context_type: "Course", context_id: course.id)
m1 = conv.add_message(teacher, "w31 hello", root_account_id: root.id)
m2 = conv.add_message(student, "w31 reply", root_account_id: root.id)
conv.update!(subject: "w31 subject")
conv2 = Conversation.initiate([teacher, student, student2], false, context_type: "Course", context_id: course.id)
conv2.add_message(teacher, "w31 group msg", root_account_id: root.id)
conv2.update!(subject: "w31 group")
cp = conv.conversation_participants.find_by(user: student)
cp.update!(starred: true, label: nil) rescue cp.update!(starred: true)
student.preferences[:inbox_labels] = ["w31 label"]
student.save!

# account notifications
an = AccountNotification.create!(account: root, subject: "w31 notice", message: "<p>notice</p>", user: User.find(ids["admin_id"]),
                                 start_at: Time.zone.parse("2026-12-01"), end_at: Time.zone.parse("2027-01-31"))

File.write(ARGV[0], JSON.generate(ids.merge(
  observer_id: observer.id, observer_pid: obp.id, ta_id: ta.id, ta_pid: tap.id, course2: course2.id,
  reply1: r1.id, reply2: r2.id, deleted_entry: del.id, announcement2: ann2.id, group_topic: gtop.id, graded_write_topic: gwtopic.id,
  page: page.id, page2: page2.id, page_url: page.url, folder: sub.id, file: file.id, quiz: quiz.id, tool: tool.id,
  module2: mod2.id, module3: mod3.id, module2_items: items.map(&:id),
  conversation: conv.id, conversation2: conv2.id, message1: m1.id, message2: m2.id, account_notification: an.id
)))
