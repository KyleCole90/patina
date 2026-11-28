# frozen_string_literal: true

# Seeds canvas_test_<slot> for the context_modules#add_item parity diff.
# Two identical modules: Rails writes into "a", Rust into "b".
require "json"

Account.ensure_dummy_root_account
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default

def make_user(name, unique_id, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id:, account: root, workflow_state: "active")
  [u, p.id]
end

teacher, teacher_pid = make_user("Prof Add", "prof_add@example.com", root)
student, student_pid = make_user("Stud Add", "stud_add@example.com", root)
course = Course.create!(name: "Add Item Course", account: root, root_account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

asg = course.assignments.create!(title: "HW", points_possible: 10, due_at: 3.days.from_now.change(usec: 0),
                                 workflow_state: "published", submission_types: "online_text_entry")
asg_unpub = course.assignments.create!(title: "Draft", workflow_state: "unpublished", submission_types: "online_text_entry")
page = course.wiki_pages.create!(title: "Page One", body: "x")
page_unpub = course.wiki_pages.create!(title: "Page Two", body: "x", workflow_state: "unpublished")
quiz = course.quizzes.create!(title: "Quiz One", quiz_type: "assignment")
quiz.publish!
quiz_unpub = course.quizzes.create!(title: "Quiz Draft", quiz_type: "practice_quiz")
att = Attachment.create!(context: course, filename: "doc.txt", display_name: "doc.txt",
                         uploaded_data: StringIO.new("hello"))
att_locked = Attachment.create!(context: course, filename: "l.txt", display_name: "locked.txt",
                                uploaded_data: StringIO.new("hello"), locked: true)
tool = course.context_external_tools.create!(name: "Launcher", consumer_key: "k", shared_secret: "s",
                                             url: "http://tool.example.com/launch", privacy_level: "public")
ma = course.context_modules.create!(name: "A")
mb = course.context_modules.create!(name: "B")
[ma, mb].each { |m| m.add_item(type: "context_module_sub_header", title: "Existing") }

puts({ course: course.id, ma: ma.id, mb: mb.id, teacher_pid:, student_pid:,
       asg: asg.id, asg_unpub: asg_unpub.id, page: page.id, page_unpub: page_unpub.id,
       quiz: quiz.id, quiz_unpub: quiz_unpub.id, att: att.id, att_locked: att_locked.id, tool: tool.id }.to_json)
