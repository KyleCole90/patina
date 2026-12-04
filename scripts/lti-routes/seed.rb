# frozen_string_literal: true

# Runs after courses-a's seed_tail3 (run.sh concatenates them, its final
# `puts` turned into `$base_seed =`), and adds files in AssessmentQuestion and QuizSubmission contexts, and LTI
# tools, registrations and keys. Prints one JSON line.
require "json"
require "stringio"

base_ids = JSON.parse($base_seed)

def mk_att(context, filename, body, user: nil)
  att = context.attachments.new(filename:, display_name: filename, content_type: "text/plain", uploaded_data: StringIO.new(body))
  att.user = user if user
  att.save!
  att
end

# AssessmentQuestion with a file in its context
bank = course.assessment_question_banks.create!(title: "Bank One")
aq = bank.assessment_questions.create!(question_data: { "question_type" => "essay_question", "question_text" => "Q?", "points_possible" => 1 })
aq_file = mk_att(aq, "aq.txt", "aq file body")

# a quiz submission with a file in its context
quiz = course.quizzes.create!(title: "Upload Quiz", quiz_type: "assignment")
quiz.quiz_questions.create!(question_data: { "question_type" => "file_upload_question", "question_text" => "Up", "points_possible" => 1 })
quiz.generate_quiz_data
quiz.publish!
qs = quiz.generate_submission(s1)
qs_file = mk_att(qs, "qs.txt", "qs file body", user: s1)
s1_file = mk_att(s1, "mine.txt", "s1 own file", user: s1)

# a deleted file owned by s1
del_file = mk_att(course, "gone.txt", "gone", user: s1)
del_file.destroy


# LTI: a 1.3 key with a registration, its root deployment and context control,
# 1.1 tools in the group and the root account, and a resource link
group = Group.find(base_ids["group"])
dk = DeveloperKey.create!(name: "Reg Key", account: root, is_lti_key: true, public_jwk_url: "http://tool.example/jwks", workflow_state: "active",
                          redirect_uris: ["http://tool.example/launch"])
reg = Lti::Registration.create!(name: "Reg One", account: root, vendor: "Test", workflow_state: "on", admin_nickname: "Reg One",
                                created_by: admin, updated_by: admin)
dk.update!(lti_registration: reg)
t13 = root.context_external_tools.create!(name: "Tool 13", consumer_key: "k13", shared_secret: "s13", url: "http://tool.example/launch",
                                          developer_key: dk, lti_version: "1.3", settings: { course_navigation: { url: "http://tool.example/launch" } })
cc = Lti::ContextControl.create!(registration: reg, deployment: t13, account: root, path: "a#{root.id}.", available: true, workflow_state: "active")
a_tool = root.context_external_tools.create!(name: "Acct Tool", consumer_key: "ak", shared_secret: "as", url: "http://tool.example/a",
                                             settings: { resource_selection: { url: "http://tool.example/ars" } })
rl = Lti::ResourceLink.create!(context: course, context_external_tool: t13, url: "http://tool.example/launch")

puts(base_ids.merge(
  dk: dk.id, dk_global: dk.global_id, reg: reg.id, reg_uuid: reg.id, t13: t13.id, cc: cc.id, a_tool: a_tool.id,
  rl: rl.id, rl_uuid: rl.lookup_uuid,
  bank: bank.id, aq: aq.id, aq_file: aq_file.id, quiz_up: quiz.id, qs: qs.id, qs_file: qs_file.id,
  s1_file: s1_file.id, del_file: del_file.id
).to_json)
