# frozen_string_literal: true

# Gate 1 fixture for SpeedGrader_LtiAssetReportsQuery with reports: a text
# submission with a processed report and an owner-hidden report on two assets.
require "json"
root = Account.default
root.enable_feature!(:lti_asset_processor)
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 RP #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_rp_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp = mk.call("S1")
course = Course.create!(name: "W12 RP #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
tool = course.context_external_tools.create!(name: "AP Tool", consumer_key: "k", shared_secret: "s",
                                             url: "http://example.com/launch", lti_version: "1.3",
                                             developer_key: DeveloperKey.create!(account: root))
a = course.assignments.create!(title: "AP", points_possible: 10, submission_types: "online_text_entry")
ap = Lti::AssetProcessor.create!(assignment: a, context_external_tool: tool, title: "Checker", url: "http://example.com/ap")
sub = a.submit_homework(s1, body: "x")
asset1 = Lti::Asset.find_or_create_by!(submission: sub, submission_attempt: 1)
asset1.update_column(:created_at, 2.minutes.ago)
asset2 = Lti::Asset.find_or_create_by!(submission: sub, submission_attempt: 2)
Lti::AssetReport.create!(asset: asset1, asset_processor: ap, report_type: "originality", timestamp: Time.zone.now,
                         processing_progress: "Processed", priority: 2, title: "Similarity",
                         result: "42% similar to other documents", visible_to_owner: true)
Lti::AssetReport.create!(asset: asset2, asset_processor: ap, report_type: "originality", timestamp: Time.zone.now,
                         processing_progress: "Failed", error_code: "EULA_NOT_ACCEPTED", priority: 0,
                         visible_to_owner: false)
File.write(ARGV[0], JSON.generate({ asg: a.id, s1_id: s1.id, teacher_pid: tp.id, student_pid: sp.id }))
