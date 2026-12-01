# frozen_string_literal: true
# Gate 1 fixtures: an appointment group over a group category whose groups'
# heap order differs from id order (updated after creation).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "agg_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk.call("AGG Teacher", "t")
s1 = mk.call("AGG S1", "s1")
s2 = mk.call("AGG S2", "s2")
s3 = mk.call("AGG S3", "s3")
out = mk.call("AGG Out", "o")
course = Account.default.courses.create!(name: "AGG", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
cat = course.group_categories.create(name: "foo")
y = Time.zone.now.year + 1
ag = AppointmentGroup.create!(title: "yay", sub_context_codes: [cat.asset_string],
                              new_appointments: [["#{y}-01-01 12:00:00", "#{y}-01-01 13:00:00"], ["#{y}-01-01 13:00:00", "#{y}-01-01 14:00:00"]],
                              contexts: [course])
ag.publish!
g1 = cat.groups.create(context: course, name: "G1")
g1.users << s1
ag.appointments.first.reserve_for g1, teacher
g2 = cat.groups.create(context: course, name: "G2")
g2.users << s2
g3 = cat.groups.create(context: course, name: "G3")
g3.users << s3
g1.update!(name: "G1 renamed")
g2.update!(description: "moved")
order = Group.connection.select_values("SELECT id FROM public.groups WHERE group_category_id = #{cat.id}")
warn "heap order #{order.inspect}"
b = "/api/v1/appointment_groups/#{ag.id}/groups"
cases = [
  ["all", "GET", b, teacher.pseudonym.id, nil],
  ["page1", "GET", "#{b}?per_page=1", teacher.pseudonym.id, nil],
  ["page2", "GET", "#{b}?per_page=1&page=2", teacher.pseudonym.id, nil],
  ["page3", "GET", "#{b}?per_page=2&page=2", teacher.pseudonym.id, nil],
  ["registered", "GET", "#{b}?registration_status=registered", teacher.pseudonym.id, nil],
  ["unregistered", "GET", "#{b}?registration_status=unregistered", teacher.pseudonym.id, nil],
  ["student", "GET", b, s2.pseudonym.id, nil],
  ["outsider", "GET", b, out.pseudonym.id, nil],
  ["users", "GET", "/api/v1/appointment_groups/#{ag.id}/users", teacher.pseudonym.id, nil],
]
cat2 = course.group_categories.create(name: "unnamed")
ag2 = AppointmentGroup.create!(title: "nil names", sub_context_codes: [cat2.asset_string],
                               new_appointments: [["#{y}-01-02 12:00:00", "#{y}-01-02 13:00:00"]], contexts: [course])
ag2.publish!
u1 = cat2.groups.create(context: course)
u2 = cat2.groups.create(context: course)
u2.update_columns(name: nil)
u1.update_columns(description: "moved", name: nil)
cases << ["nil names", "GET", "/api/v1/appointment_groups/#{ag2.id}/groups", teacher.pseudonym.id, nil]
puts "FIXTURES=" + JSON.generate(cases:)
