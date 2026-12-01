# frozen_string_literal: true
# Gate 1 fixtures for an ADHOC override update (a write): two identical
# sets, one per server. Each lists the order Rails' preload pluck gives on
# its own rows, read here before the request.
require "json"
def build(side)
  tag = "#{side}_#{Process.pid}_#{rand(100_000)}"
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "ovu_#{key}_#{tag}@example.com", account: Account.default)
    u
  end
  teacher = mk.call("OVU T", "t")
  course = Account.default.courses.create!(name: "OVU", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  studs = (1..5).map { |i| s = mk.call("OVU S#{i}", "s#{i}"); course.enroll_student(s, enrollment_state: "active"); s }
  course.enroll_student(studs[2], enrollment_state: "active", section: course.course_sections.create!(name: "S2"), allow_multiple_enrollments: true)
  outsider = mk.call("OVU O", "o")
  a = course.assignments.create!(title: "A", workflow_state: "published")
  ov = a.assignment_overrides.create!(set_type: "ADHOC", title: "x")
  [3, 0, 4, 1, 2].each { |i| ov.assignment_override_students.create!(user: studs[i]) }
  ov.assignment_override_students.where(user_id: studs[4].id).update_all(updated_at: Time.now)
  order = AssignmentOverrideStudent.connection.select_rows(<<~SQL).map { |r| r[1].to_i }
    SELECT DISTINCT "assignment_override_students"."assignment_override_id", "assignment_override_students"."user_id" FROM "public"."assignment_override_students" INNER JOIN "public"."enrollments" ON assignment_override_students.user_id=enrollments.user_id WHERE "assignment_override_students"."assignment_override_id" = #{ov.id} AND "assignment_override_students"."workflow_state" = 'active' AND "enrollments"."course_id" = #{course.id} AND (enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))
  SQL
  { path: "/api/v1/courses/#{course.id}/assignments/#{a.id}/overrides/#{ov.id}.json", t: teacher.pseudonym.id,
    o: outsider.pseudonym.id, s: studs.map(&:id), keep: studs[0].id, order:, ov: ov.id }
end
puts "FIXTURES=" + JSON.generate(rails: build("r"), rust: build("u"))
