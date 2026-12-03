# frozen_string_literal: true
# Twin fixtures (rails/rust) for assignment writes whose version yaml lists
# attachment_associations (simply_versioned versioned_associations).
require "json"

account = Account.default
account.enable_feature!(:allow_attachment_association_creation)
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "w16a_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "W16A Teacher", "t", tag)
student = mk(account, "W16A Student", "s", tag)
out = { teacher: teacher.pseudonym.id, student: student.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "W16A #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  files = Array.new(3) do |i|
    Attachment.create!(context: course, filename: "f#{i}.txt", display_name: "f#{i}.txt", content_type: "text/plain",
                       size: 2, workflow_state: "processed", user: teacher)
  end
  link = ->(f) { %(<p><a href="/courses/#{course.id}/files/#{f.id}/download">#{f.display_name}</a></p>) }
  mk_asg = lambda do |title|
    a = course.assignments.build(title:, points_possible: 5, submission_types: "online_text_entry",
                                 workflow_state: "published", description: link.call(files[0]))
    a.updating_user = teacher
    a.save!
    a
  end
  keep = mk_asg.call("AA keep")
  relink = mk_asg.call("AA relink")
  doomed = mk_asg.call("AA doomed")
  mod = course.context_modules.create!(name: "W16A M")
  tag = mod.add_item(type: "assignment", id: relink.id)
  out[side] = { tag: tag.id, mod: mod.id, course: course.id, group: keep.assignment_group_id, keep: keep.id, relink: relink.id, doomed: doomed.id,
                f0: files[0].id, f1: files[1].id, f2: files[2].id }
end
puts "W16A_FIXTURES=" + JSON.generate(out)
