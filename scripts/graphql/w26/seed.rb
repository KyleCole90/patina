# frozen_string_literal: true

# Extend the w22 seed with comments, an inbox conversation and New Quizzes.
require "json"
require "net/http"
s = JSON.parse(File.read(ARGV.fetch(0)))
teacher = Pseudonym.find(s.fetch("teacher_pid")).user
student = User.find(s.fetch("student_id"))
course = Course.find(s.fetch("course"))
# The probe freezes time in May. The slot template only precreates
# weekly delivery tables near today's date.
CanvasPartman::PartitionManager.create(Message).create_partition(Time.utc(2026, 5, 4), graceful: true)
root = course.root_account
a = course.assignments.create!(title: "Video comments", submission_types: "online_text_entry", points_possible: 5)
sub = a.submit_homework(student, submission_type: "online_text_entry", body: "Text")
mo = MediaObject.create!(media_id: "e_ready", media_type: "video", title: "Clip", context: student, user: student)
mo.media_tracks.create!(locale: "en", content: "Text", kind: "subtitles", user: student)
sub.submission_comments.create!(author: student, comment: "video", attempt: 1, media_comment_id: mo.media_id, media_comment_type: "video")
cp = teacher.initiate_conversation([student])
msg = cp.add_message("hello")
msg.update_columns(media_comment_id: mo.media_id, media_comment_type: "video")
s.merge!(sub: sub.id, conv: cp.conversation_id, media: mo.id)
PluginSetting.where(name: "kaltura").delete_all
PluginSetting.create!("name" => "kaltura", settings: {
                        "partner_id" => "1234", "subpartner_id" => "123400", "domain" => "fake-kaltura-7:8080",
                        "resource_domain" => "kaltura.example.com", "rtmp_domain" => "rtmp.example.com", "protocol" => "http",
                        "secret_key" => "sek", "user_secret_key" => "usk", "player_ui_conf" => "11", "kcw_ui_conf" => "12",
                        "upload_ui_conf" => "13", "js_uploader" => "yes"
                      })
root.settings[:provision] = { "outcomes" => { consumer_key: "ck", jwt_secret: "secret", domain: "outcomes.fake.test" } }
root.save!
root.enable_feature!(:improved_outcomes_management)
root.enable_feature!(:outcome_alignment_summary_with_new_quizzes)
o1 = LearningOutcome.create!(context: course, short_description: "O1", title: "O1")
o2 = LearningOutcome.create!(context: course, short_description: "O2", title: "O2")
course.root_outcome_group.add_outcome(o1)
course.root_outcome_group.add_outcome(o2)
classic = a
o1.align(classic, course)
tool_name = "Quizzes 2"
tool = course.context_external_tools.create!(name: tool_name, tool_id: tool_name, consumer_key: "k", shared_secret: "s",
                                             url: "https://quiz.example.com/launch", domain: "quiz.example.com")
nq = course.assignments.create!(title: "NQ", submission_types: "external_tool", points_possible: 3,
                                external_tool_tag_attributes: { content: tool, url: tool.url })
nq2 = course.assignments.create!(title: "NQ2", submission_types: "external_tool", points_possible: 3,
                                 external_tool_tag_attributes: { content: tool, url: tool.url })
nq3 = course.assignments.create!(title: "NQ unpublished", submission_types: "external_tool", workflow_state: "unpublished",
                                 external_tool_tag_attributes: { content: tool, url: tool.url })
aq = ->(id, artifact, type = "quizzes.quiz") { { artifact_type: type, artifact_id: artifact, associated_asset_type: "canvas.assignment.quizzes", associated_asset_id: id&.to_s } }
state = {
  outcomes: [
    { external_id: o1.id.to_s, alignments: [aq.(nq.id, "art1"), aq.(nil, "art2"), aq.(999_999, "art3"), aq.(nq3.id, "art4"), aq.(classic.id, "art5")] },
    { external_id: o2.id.to_s, alignments: [aq.(nq2.id, "item9", "quizzes.item").merge(title: "Question")] },
    { external_id: o2.id, alignments: [aq.(nq.id, "artx")] },
  ],
  alignments_pages: 2
}
Net::HTTP.post(URI("http://outcomes.fake.test/__state"), state.to_json, "Content-Type" => "application/json")
s["og"] = course.root_outcome_group.id
File.write(ARGV.fetch(0), JSON.generate(s))
