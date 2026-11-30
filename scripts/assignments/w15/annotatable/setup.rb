# frozen_string_literal: true
# Twin courses (usage rights required) with PDFs; POST student annotation
# assignments (copy_to_student_annotation_documents_folder).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "AN Teacher")
teacher.pseudonyms.create!(unique_id: "an_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "AN Student")
student.pseudonyms.create!(unique_id: "an_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  sub = Account.default.sub_accounts.create!(name: "AN sub #{side}")
  sub.settings[:usage_rights_required] = true
  sub.save!
  course = sub.courses.create!(name: "AN", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  other = sub.courses.create!(name: "AN other", workflow_state: "available")
  ur = course.usage_rights.create!(use_justification: "own_copyright", legal_copyright: "Me")
  pdf = ->(c, name) { c.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4 #{name}"), filename: name, display_name: name, content_type: "application/pdf") }
  with_ur = pdf.call(course, "with rights.pdf")
  with_ur.update!(usage_rights: ur)
  no_ur = pdf.call(course, "no rights.pdf")
  foreign = pdf.call(other, "foreign.pdf")
  group = course.assignment_groups.create!(name: "G")
  gc = course.group_categories.create!(name: "GC")
  out[side] = { course: course.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id, with_ur: with_ur.id,
                no_ur: no_ur.id, foreign: foreign.id, group: group.id, gc: gc.id }
end
puts "FIXTURES=" + JSON.generate(out)
