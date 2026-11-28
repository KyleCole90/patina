# frozen_string_literal: true

# Gate 1 fixture for the tail: GetTotalRecipients on a differentiation tag,
# LTI asset processors with no reports, GetInboxSubmissionComments.
require "json"
root = Account.default
root.enable_feature!(:lti_asset_processor)
root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 MS #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_ms_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, sp = mk.call("S1")
s2, = mk.call("S2")
course = Course.create!(name: "W12 MS #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
cat = course.group_categories.create!(name: "Tags #{tag}", non_collaborative: true)
dtag = cat.groups.create!(name: "Tag A", context: course, non_collaborative: true)
dtag.add_user(s1)
tool = course.context_external_tools.create!(name: "AP Tool", consumer_key: "k", shared_secret: "s",
                                             url: "http://example.com/launch", lti_version: "1.3",
                                             developer_key: DeveloperKey.create!(account: root))
a = course.assignments.create!(title: "AP", points_possible: 10, submission_types: "online_text_entry")
Lti::AssetProcessor.create!(assignment: a, context_external_tool: tool, title: "Checker", url: "http://example.com/ap")
sub = a.submit_homework(s1, body: "x")
cs = course.assignments.create!(title: "C", points_possible: 10).find_or_create_submission(s1)
cs.submission_comments.create!(comment: "first", author: teacher)
cs.submission_comments.create!(comment: "second", author: s1)
File.write(ARGV[0], JSON.generate({ course_id: course.id, teacher_id: teacher.id, teacher_pid: tp.id, s1_id: s1.id,
                                    student_pid: sp.id, tag: dtag.id, asg: a.id, csub: cs.id }))
