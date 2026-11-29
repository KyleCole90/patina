# frozen_string_literal: true
# Gate 1 fixtures for GET /api/v1/courses/:id/users?include[]=custom_links
# with an admin analytics tool installed.
require "json"
root = Account.default
unless root.context_external_tools.active.where(tool_id: ContextExternalTool::ADMIN_ANALYTICS).exists?
  root.context_external_tools.create!(
    name: "Admin Analytics", shared_secret: "1", consumer_key: "1", url: "http://admin_analytics.example.com/",
    tool_id: ContextExternalTool::ADMIN_ANALYTICS,
    settings: { course_navigation: { canvas_icon_class: "icon-analytics" }, student_context_card: { canvas_icon_class: "icon-analytics" } }
  )
end
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
out = {}
[[:on, true], [:off, false]].each do |key, flag|
  c = Course.create!(name: "Links #{key}", account: root)
  c.offer!
  c.enable_feature!(:analytics_2) if flag
  t = mk.("Links Teacher"); ta = mk.("Links TA"); s1 = mk.("Links Student"); s2 = mk.("Links Done")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_ta(ta, enrollment_state: "active")
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_student(s2, enrollment_state: "active").conclude
  out[key] = { course: c.id, teacher: t.pseudonyms.first.id, ta: ta.pseudonyms.first.id, student: s1.pseudonyms.first.id }
end
puts JSON.generate(out)
