# Seeds canvas_test_$SLOT: ContextExternalTool module items (iframe, new tab, must_view requirement).
require "json"
tag = SecureRandom.hex(4)
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "mt_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("MT Teacher", "t", tag)
s1 = mk("MT Student One", "s1", tag)
s2 = mk("MT Student Two", "s2", tag)
s3 = mk("MT Student Three", "s3", tag)
course = Account.default.courses.create!(name: "MT #{tag}", course_code: "MT-#{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
tool = course.context_external_tools.create!(url: "http://www.justanexamplenotarealwebsite.com/tool1", domain: "justanexamplenotarealwebsite.com",
                                             shared_secret: "test123", consumer_key: "test123", name: "tool 1")
m = course.context_modules.create!(name: "MT Module")
a = m.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Tool Item")
b = m.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "New Tab Item", new_tab: true)
m2 = course.context_modules.create!(name: "MT Required")
c = m2.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Must View")
m2.completion_requirements = [{ id: c.id, type: "must_view" }]
m2.save!
m3 = course.context_modules.create!(name: "MT Locked")
d = m3.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Behind Prereq")
e = m3.add_item(type: "external_url", url: "http://example.com/locked", title: "Locked URL")
m3.prerequisites = [{ id: m2.id, type: "context_module", name: m2.name }]
m3.save!
[a, b, c, d, e].each(&:publish!)
puts "FIXTURES=" + JSON.generate({ course: course.id, a: a.id, b: b.id, c: c.id, d: d.id, e: e.id, m2: m2.id, t: teacher.pseudonym.id, s1: s1.pseudonym.id, s2: s2.pseudonym.id, s3: s3.pseudonym.id, u1: s1.id, u2: s2.id })
