# Seeds canvas_test_$SLOT: LTI 1.1 external_tool assignments (iframe and new tab) in one course;
# both servers are sent the same rows, so the HMAC-derived LTI ids compare directly.
require "json"
tag = SecureRandom.hex(4)
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "xt_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("XT Teacher", "t", tag)
student = mk("XT Student", "s", tag)
outsider = mk("XT Outsider", "o", tag)
course = Account.default.courses.create!(name: "XT #{tag}", course_code: "XT-#{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
t1 = course.context_external_tools.create!(url: "http://www.justanexamplenotarealwebsite.com/tool1", domain: "justanexamplenotarealwebsite.com",
                                           shared_secret: "test123", consumer_key: "test123", name: "tool 1")
mkasg = lambda do |title, opts = {}, tag_opts = {}|
  a = course.assignments.create!({ title:, submission_types: "external_tool", points_possible: 10, workflow_state: "published" }.merge(opts))
  a.create_external_tool_tag({ url: t1.url }.merge(tag_opts))
  a.external_tool_tag.update_attribute(:content_type, "ContextExternalTool")
  a
end
a = mkasg.call("test1")
b = mkasg.call("newtab", {}, { new_tab: true })
c = mkasg.call("described & due", { description: "value for description", due_at: Time.zone.parse("2027-01-15 18:00"), points_possible: 1.5, omit_from_final_grade: true })
d = mkasg.call("unpublished", { workflow_state: "unpublished" })
hw = course.context_external_tools.create!(url: "http://www.justanexamplenotarealwebsite.com/hw", domain: "justanexamplenotarealwebsite.com",
                                           shared_secret: "s", consumer_key: "k", name: "HW <tool>")
hw.homework_submission = { url: "http://www.justanexamplenotarealwebsite.com/hw/submit", text: "Submit from HW" }
hw.save!
e = course.assignments.create!(title: "upload", submission_types: "online_upload,online_url", points_possible: 5, workflow_state: "published")
puts "FIXTURES=" + JSON.generate({ course: course.id, a: a.id, b: b.id, c: c.id, d: d.id, e: e.id, t: teacher.pseudonym.id, s: student.pseudonym.id, o: outsider.pseudonym.id })
