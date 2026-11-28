# frozen_string_literal: true

# Fixtures for the process_incoming diff: a course, a teacher, and files in
# course, group and user contexts.
require "json"

Rails.cache.clear
root = Account.default
ts = Time.now.to_i
teacher = User.create!(name: "IT")
tp = teacher.pseudonyms.create!(unique_id: "it-#{ts}@example.com", account: root)
course = root.courses.create!(name: "I", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
group = course.groups.create!(name: "ig")
mk = ->(ctx) { Attachment.create!(context: ctx, filename: "f.png", content_type: "image/png", uploaded_data: StringIO.new("x")) }
puts JSON.generate(course_id: course.id, teacher_id: teacher.id, att_id: mk.call(course).id,
                   group_att_id: mk.call(group).id, user_att_id: mk.call(teacher).id,
                   users: { teacher: tp.id })
