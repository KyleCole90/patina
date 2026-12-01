# Seeds canvas_test_$SLOT for gate 1 of lti/asset_processor_launch#launch_report:
# per server, a 1.3 tool behind an asset processor on a text-entry assignment,
# a student's submission with an Lti::Asset and an originality report.
require "json"
tag = SecureRandom.hex(4)
Account.default.enable_feature!(:lti_asset_processor)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "rr_#{key}_#{side}_#{tag}@example.com", account: Account.default)
    u
  end
  teacher = mk.call("Rr Teacher", "t")
  student = mk.call("Rr Student", "s")
  other = mk.call("Rr Other", "o")
  teacher.communication_channels.create!(path: "rr_t_#{side}_#{tag}@example.com", path_type: "email").confirm!
  course = Account.default.courses.create!(name: "RR #{tag}", course_code: "RR-#{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(other, enrollment_state: "active")
  key = DeveloperKey.create!(account: course.account, scopes: ["https://purl.imsglobal.org/spec/lti/scope/noticehandlers",
                                                              "https://purl.imsglobal.org/spec/lti/scope/eula/user"])
  key.developer_key_account_bindings.first.update!(workflow_state: "on")
  tool = course.context_external_tools.create!(name: "RR tool #{side}", consumer_key: "k", shared_secret: "s", url: "https://rr.example.com/launch",
                                               domain: "rr.example.com", lti_version: "1.3", developer_key: key,
                                               workflow_state: "public",
                                               custom_fields: { "has_expansion" => "$Canvas.user.id", "no_expansion" => "foo" })
  a = course.assignments.create!(title: "RR asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
  ap = Lti::AssetProcessor.create!(assignment: a, context_external_tool: tool, url: tool.url, title: "RR ap", text: "text",
                                   report: { "url" => "https://rr.example.com/report" })
  sub = a.submit_homework(student, submission_type: "online_text_entry", body: "hello")
  asset = Lti::Asset.find_by(submission: sub, submission_attempt: sub.attempt) || Lti::Asset.create!(submission: sub, submission_attempt: sub.attempt)
  rep = Lti::AssetReport.create!(asset_processor: ap, asset:, report_type: "originality", timestamp: Time.zone.now, title: "Report",
                                 priority: 0, processing_progress: "NotReady", visible_to_owner: true)
  out[side] = { course: course.id, a: a.id, ap: ap.id, rep: rep.id, tool: tool.id, key: key.global_id, sub: sub.id,
                t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id, o: other.pseudonyms.first.id,
                ut: teacher.id, us: student.id, uo: other.id }
end
puts JSON.generate(out)
