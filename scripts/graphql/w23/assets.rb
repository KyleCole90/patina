# frozen_string_literal: true

# Separate snapshot based on w22/seed.rb.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
topic = DiscussionTopic.find(seed.fetch("g2"))
assignment = topic.assignment
assignment.publish! unless assignment.published?
student = User.find(seed.fetch("student_id"))
other = User.create!(name: "Other student")
course.enroll_student(other, enrollment_state: "active")
tool = course.context_external_tools.create!(name: "Review", url: "https://example.com/review",
                                             consumer_key: "key", shared_secret: "secret")
tool.update_column(:settings, {
                     activity_asset_processor: { text: "Check work", icon_url: "https://example.com/assignment.png" },
                     activity_asset_processor_contribution: { text: "Contributions", icon_url: "https://example.com/entry.png" },
                     environments: { domain: "other.example.com" }
                   })
processors = 2.times.map do |i|
  Lti::AssetProcessor.create!(assignment:, context_external_tool: tool, title: "Review #{i}", text: "Details",
                              url: tool.url, iframe: { width: 900, height: 600 },
                              window: { width: 900, height: 600, targetName: "review", windowFeatures: "top=0" },
                              icon: i.zero? ? nil : { url: "https://example.com/custom.png" })
end
entry = topic.discussion_entries.create!(user: student, message: "Draft")
entry.update!(message: "<p>Updated &amp; saved</p>")
sub = assignment.find_or_create_submission(student)
mate = assignment.find_or_create_submission(other)
group = course.groups.create!(name: "Peers")
[sub, mate].each { |s| s.update_columns(group_id: group.id, submission_type: "discussion_topic", attempt: 2) }
def report(processor, asset, title, visible: true, progress: "Processed")
  Lti::AssetReport.create!(asset_processor: processor, asset:, title:, report_type: "originality", timestamp: Time.zone.now,
                           processing_progress: progress, visible_to_owner: visible, priority: 0, result: "Long originality result")
end
entry.discussion_entry_versions.reload.each do |version|
  asset = Lti::Asset.create!(submission: sub, discussion_entry_version: version)
  report(processors.first, asset, "Revision #{version.version}")
  report(processors.last, asset, "Hidden #{version.version}", visible: false)
end
report(processors.first, Lti::Asset.create!(submission: sub, submission_attempt: 1), "Earlier")
report(processors.first, Lti::Asset.create!(submission: sub, submission_attempt: 2), "Pending", progress: "Pending")
report(processors.last, Lti::Asset.create!(submission: mate, submission_attempt: 2), "Peer")
seed.merge!(asset_assignment: assignment.id, asset_submission: sub.id, asset_mate: mate.id)
File.write(ARGV.fetch(0), JSON.generate(seed))
