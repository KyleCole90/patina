# frozen_string_literal: true

# Add an independent course to the w22 fixture for module connections.
require "json"

seed = JSON.parse(File.read(ARGV.fetch(0)))
student = User.find(seed.fetch("student_id"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
observer = User.create!(name: "Module observer")
pid = observer.pseudonyms.create!(unique_id: "modules_#{observer.id}", account: Account.default)
course = Course.create!(name: "Module visibility", account: Account.default, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
mod = course.context_modules.create!(name: "Published")
page = course.wiki_pages.create!(title: "Student page", body: "visible")
tag = mod.add_item(type: "wiki_page", id: page.id)
mod.add_item(type: "external_url", title: "External", url: "https://example.com/")
mod.add_item(type: "context_module_sub_header", title: "Unpublished").update!(workflow_state: "unpublished")
attachment = course.attachments.create!(uploaded_data: StringIO.new("example"), filename: "module.txt", display_name: "module.txt")
file_tag = mod.add_item(type: "attachment", id: attachment.id)
tool = course.context_external_tools.create!(name: "Module tool", consumer_key: "key", shared_secret: "secret", url: "https://example.com/tool")
mod.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: tool.name)
mod.update!(completion_requirements: { tag.id => { type: "must_view" } })
private_mod = course.context_modules.create!(name: "Hidden")
private_mod.update!(workflow_state: "unpublished")
graded = course.context_modules.create!(name: "Assignment overrides")
assignment = course.assignments.create!(name: "Individual", points_possible: 10, due_at: "2026-04-01T05:00:00Z")
assignment.publish! unless assignment.published?
assignment.find_or_create_submission(student)
graded.add_item(type: "assignment", id: assignment.id)
assignment.update!(only_visible_to_overrides: true)
prog = mod.evaluate_for(student)
seed.merge!(observer_pid: pid.id, modules_course: course.id, visible_module: mod.id, hidden_module: private_mod.id,
            graded_module: graded.id, progression: prog.id, individual: assignment.id, module_file: attachment.id, file_tag: file_tag.id, page_tag: tag.id)
File.write(ARGV.fetch(0), JSON.generate(seed))
