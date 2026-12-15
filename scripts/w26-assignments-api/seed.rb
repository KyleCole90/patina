# frozen_string_literal: true

# Gate 1 seed for w26 assignment API. Request clock: 2026-05-04 12:00 UTC.
require "json"
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, locale = nil)
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
{ "teach" => nil, "teach_es" => "es", "teach_fr" => "fr", "stu" => nil, "stu_es" => "es", "other" => nil }.each do |k, loc|
  u, p = make_user(root, k.tr("_", " "), loc)
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end
course = root.courses.create!(name: "Assignment API", workflow_state: "available")
%w[teach teach_es teach_fr].each { |k| course.enroll_teacher(users[k], enrollment_state: "active") }
%w[stu stu_es].each { |k| course.enroll_student(users[k], enrollment_state: "active") }
out[:course] = course.id
out[:dated] = course.assignments.create!(title: "Dated", points_possible: 10, submission_types: "online_text_entry",
                                         sis_source_id: "external-42", due_at: Time.utc(2026, 5, 5, 18),
                                         unlock_at: Time.utc(2026, 5, 1, 12), lock_at: Time.utc(2026, 6, 1, 3, 30)).id
# --- G. grading periods: closed (Jan-Mar, closed Apr 1) and open (Apr-Jun)
term = root.enrollment_terms.create!(name: "Quarterly")
gc = root.courses.create!(enrollment_term: term, name: "GP Course", workflow_state: "available")
gc.enroll_teacher(users["teach"], enrollment_state: "active")
gc.enroll_student(users["stu"], enrollment_state: "active")
gpg = root.grading_period_groups.create!(title: "Year")
gpg.enrollment_terms << gc.enrollment_term
gp_closed = gpg.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 31, 23, 59), close_date: Time.utc(2026, 4, 1))
gp_open = gpg.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 4, 1), end_date: Time.utc(2026, 6, 30, 23, 59), close_date: Time.utc(2026, 7, 1))
g_closed = gc.assignments.create!(title: "Closed Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                  due_at: Time.utc(2026, 3, 15, 18), description: "<p>d</p>")
g_open = gc.assignments.create!(title: "Open Asg", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                                due_at: Time.utc(2026, 5, 20, 18))
# graded directly: the seed's real clock is past both close dates
{ g_closed => 8, g_open => 7 }.each do |a, sc|
  a.submissions.find_by!(user: users["stu"]).update_columns(score: sc, grade: sc.to_s, workflow_state: "graded",
                                                             graded_at: Time.utc(2026, 4, 2), grader_id: users["teach"].id)
end
out.merge!(gc: gc.id, g_closed: g_closed.id, g_open: g_open.id, gp_closed: gp_closed.id, gp_open: gp_open.id)
def rubric_for(course, title, points)
  course.rubrics.create!(title:, points_possible: points, data: [{ id: "c1", description: "Crit", points:, ratings: [{ id: "r1", description: "Full", points: }, { id: "r2", description: "None", points: 0 }] }])
end
now = Time.utc(2026, 5, 4, 12).to_i
mint = lambda do |dk, scopes, **over|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 3600, jti: SecureRandom.uuid, scopes: scopes.join(" ") }.merge(over).compact)
end
all = TokenScopes::LTI_AGS_SCOPES + [TokenScopes::LTI_NRPS_V2_SCOPE, TokenScopes::LTI_AGS_SHOW_PROGRESS_SCOPE]
ro = ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly", "https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly"]
registration = lambda do |account, name, admin|
  config = { title: "AGS tool", description: "AGS", target_link_uri: "http://ags.example.com/launch",
             oidc_initiation_url: "http://ags.example.com/login", public_jwk_url: "http://ags.example.com/jwks",
             redirect_uris: ["http://ags.example.com/launch"], scopes: all, domain: "ags.example.com", privacy_level: "public",
             launch_settings: { text: "AGS" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
  reg = Lti::CreateRegistrationService.call(account:, created_by: admin, registration_params: { name: },
                                            configuration_params: config, overlay_params: {},
                                            developer_key_params: { is_lti_key: true, public_jwk_url: "http://ags.example.com/jwks", name:, scopes: all })
  reg.deployments.first.context_controls.first.update!(available: true)
  Lti::AccountBindingService.call(account:, registration: reg, user: admin, workflow_state: :on)
  reg
end
reg = registration.call(root, "Assignment API AGS", users["teach"])
dk = reg.developer_key
out[:write_token] = mint.call(dk, all)
out[:read_token] = mint.call(dk, ro)
%w[plain rubric topic deleted].each do |type|
  a = course.assignments.create!(title: "AGS #{type}", points_possible: 10, submission_types: "online_text_entry")
  if type == "rubric"
    rubric_for(course, "Rubric", 10).associate_with(a, course, purpose: "grading", use_for_grading: true)
  elsif type == "topic"
    course.discussion_topics.create!(assignment: a, title: a.title, user: users["teach"], message: "Linked")
  end
  item = a.line_items.create!(label: type, score_maximum: 10, client_id: dk.global_id, coupled: false)
  a.update_column(:workflow_state, "deleted") if type == "deleted"
  out[type] = item.id
end
draft = course.quizzes.create!(title: "Draft", quiz_type: "assignment", workflow_state: "unpublished")
draft.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "Prompt", points_possible: 5 })
out[:draft] = draft.reload.assignment_id
published = course.quizzes.create!(title: "Published", quiz_type: "assignment", points_possible: 3)
published.publish!
out[:published] = published.reload.assignment_id
out[:section] = course.course_sections.create!(name: "Second").id
%w[visible hidden module_locked disabled].each do |kind|
  topic = DiscussionTopic.create_graded_topic!(course:, title: kind, user: users["teach"])
  topic.assignment.update!(only_visible_to_overrides: true) if kind == "hidden"
  if kind == "module_locked"
    mod = course.context_modules.create!(name: "Locked", unlock_at: Time.utc(2027, 1, 1))
    mod.add_item(type: "discussion_topic", id: topic.id)
  end
  topic.assignment.update!(workflow_state: "unpublished") if kind == "disabled"
  out[kind] = topic.assignment_id
end
pr_course = root.courses.create!(name: "Peer reviews", workflow_state: "available")
pr_course.enroll_teacher(users["teach"], enrollment_state: "active")
pr_course.enable_feature!(:peer_review_allocation_and_grading)
pr = pr_course.assignments.create!(title: "Peer review", points_possible: 10, peer_reviews: true, peer_review_count: 2,
                                   submission_types: "online_text_entry", workflow_state: "published")
PeerReview::PeerReviewCreatorService.call(parent_assignment: pr, points_possible: 4, grading_type: "points",
                                         due_at: Time.utc(2027, 5, 7, 12))
parent_override = pr.assignment_overrides.create!(set: pr_course.default_section, due_at: Time.utc(2027, 5, 7, 12), due_at_overridden: true)
pr.reload.peer_review_sub_assignment.assignment_overrides.create!(parent_override:, set: pr_course.default_section, due_at: Time.utc(2027, 5, 8, 12), due_at_overridden: true)
out[:pr_course] = pr_course.id
out[:item] = pr_course.context_modules.create!(name: "Reviews").add_item(type: "assignment", id: pr.id).id
out[:moderated] = course.assignments.create!(title: "Moderated", points_possible: 5, submission_types: "online_upload", moderated_grading: true, grader_count: 2).id
root.settings[:suppress_assignments] = true
root.save!
%w[duplicating failed_to_duplicate migrating importing outcome_alignment_cloning].each do |state|
  a = course.assignments.create!(title: state, submission_types: "online_upload")
  a.update_column(:workflow_state, state)
  out[state] = a.id
end
sub = root.sub_accounts.create!(name: "Plagiarism")
sub.turnitin_account_id = "12345"
sub.turnitin_shared_secret = "test-only"
sub.settings[:enable_turnitin] = true
sub.save!
tiic = sub.courses.create!(name: "Reports", workflow_state: "available")
tiic.enroll_teacher(users["teach"], enrollment_state: "active")
out[:tiic] = tiic.id
out[:tii] = tiic.assignments.create!(title: "Essay", submission_types: "online_upload").id
out[:tool] = reg.deployments.first.id
out[:tool_asg] = course.assignments.create!(title: "LTI assignment", submission_types: "external_tool", points_possible: 10,
                                           external_tool_tag_attributes: { "content_type" => "ContextExternalTool", "content_id" => out[:tool], "url" => "http://ags.example.com/launch" }).id
root.settings[:provision] = { "lti" => "lti url" }
root.save!
root.enable_feature!(:newquizzes_on_quiz_page)
gc.enable_feature!(:quizzes_next)
gc.enable_feature!(:post_grades)
old_quiz = gc.quizzes.create!(title: "Legacy", quiz_type: "assignment", points_possible: 20)
old_quiz.update_column(:points_possible, 20)
old_quiz.assignment.update_column(:post_to_sis, true)
out[:legacy] = old_quiz.id
quiz_reg = registration.call(root, "Quiz registration", users["teach"])
quiz_reg.deployments.first.update_columns(tool_id: "Quizzes 2", url: "https://quizzes.example.com/launch", domain: "quizzes.example.com")
out[:no_points] = gc.quizzes.create!(title: "Empty", quiz_type: "assignment").id
prior = course.assignments.create!(title: "Scored", submission_types: "online_text_entry", points_possible: 12)
prior.submissions.find_by!(user: users["stu"]).update_columns(score: 9, grade: "9", workflow_state: "graded",
                                                            graded_at: Time.utc(2026, 3, 5), submitted_at: Time.utc(2026, 3, 2))
out[:prior] = prior.id
root.enable_feature!(:lti_asset_processor)
essay = course.assignments.create!(title: "Document", submission_types: "online_upload")
processor = essay.lti_asset_processors.create!(context_external_tool: reg.deployments.first, title: "Original", url: "http://ags.example.com/process")
out[:essay] = essay.id
out[:processor] = processor.id
out[:token] = users["teach"].access_tokens.create!(purpose: "Processor API").full_token
src = root.courses.create!(name: "Source course", workflow_state: "available")
src.enroll_teacher(users["teach"], enrollment_state: "active")
src.wiki_pages.create!(title: "Reference", user: users["teach"], body: "Read this")
out[:source] = src.id
out[:reference] = src.attachments.create!(uploaded_data: StringIO.new("reference"), filename: "test.txt", display_name: "test.txt",
                                          folder: Folder.root_folders(src).first, content_type: "text/plain").id
if ENV["ASG_NOTIFY"] == "notify"
  restricted = course.assignments.create!(title: "Differentiated", submission_types: "online_upload", workflow_state: "unpublished", only_visible_to_overrides: true)
  override = restricted.assignment_overrides.create!(due_at: Time.utc(2026, 5, 16, 18), due_at_overridden: true)
  override.assignment_override_students.create!(user: users["stu"])
  out[:only] = restricted.id
  open_asg = course.assignments.create!(title: "Everyone", submission_types: "online_upload", workflow_state: "unpublished")
  override = open_asg.assignment_overrides.create!(due_at: Time.utc(2026, 5, 16, 18), due_at_overridden: true)
  override.assignment_override_students.create!(user: users["stu"])
  out[:everyone] = open_asg.id
  obs, = make_user(root, "observer")
  course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: users["stu"].id)
  CommunicationChannel.update_all(workflow_state: "active")
  Notification.create!(name: "Assignment Due Date Changed", category: "Due Date")
  Notification.create!(name: "Assignment Due Date Override Changed", category: "Due Date")
  Notification.create!(name: "Assignment Changed", category: "Course Content")
  Notification.create!(name: "Assignment Created", category: "Due Date")
end

if ENV["ASG_NOTIFY"] == "copies"
  folder = course.context_modules.create!(name: "Tools")
  prior.assignment_configuration_tool_lookups.create!(tool: reg.deployments.first, context_type: "Course", tool_product_code: "Fixture", tool_vendor_code: "Vendor", tool_resource_type_code: "Resource")
  %w[essay tool_asg prior visible].each do |key|
    out["dup_#{key}"] = folder.add_item(type: "assignment", id: out[key.to_sym] || out.fetch(key)).id
  end
  quiz_tool = quiz_reg.deployments.first
  nq = gc.assignments.create!(submission_types: "external_tool", title: "New quiz", points_possible: 12, external_tool_tag_attributes: {"content_type" => "ContextExternalTool", "content_id" => quiz_tool.id, "url" => quiz_tool.url})
  out[:dup_nq] = gc.context_modules.create!(name: "Quizzes").add_item(type: "assignment", id: nq.id).id
  out[:nq_module] = ContentTag.find(out[:dup_nq]).context_module_id

  %w[video/mp4 audio/mpeg application/pdf text/plain].each do |ct|
    fn = "Document.#{ct.split('/').last}"
    doc = course.attachments.create!(uploaded_data: StringIO.new(ct), filename: fn, display_name: fn, content_type: ct, folder: Folder.root_folders(course).first)
    doc.update_columns(display_name: "") if ct == "application/pdf"
    out[ct] = doc.id
  end
  PluginSetting.where(name: "canvadocs").delete_all
  PluginSetting.create!(name: "canvadocs", settings: {"api_key" => "gate1", "base_url" => "http://fake-canvadocs-1:8080/1", "annotations_supported" => true})
  root.enable_feature!(:course_copy_alignments)
  root.settings[:provision] = { "outcomes" => { consumer_key: "gate", jwt_secret: "gate-secret", domain: "clone.fake.test" } }
  root.save!
  original = course.assignments.create!(title: "Copy from", submission_types: "online_text_entry")
  %w[accepted malformed unavailable].each do |mode|
    target = course.assignments.create!(title: mode, points_possible: 5, submission_types: "online_text_entry")
    target.update_columns(workflow_state: "duplicating", duplicate_of_id: original.id)
    out[mode] = target.id
  end
end
if ENV["ASG_NOTIFY"] == "children"
  wc = root.courses.create!(name: "Path pages", workflow_state: "available")
  wc.conditional_release = true
  wc.save!
  wc.enroll_teacher(users["teach"], enrollment_state: "active")
  out[:wc] = wc.id
  out[:path] = wc.assignments.create!(title: "Path assignment", submission_types: "none").id
  wp = wc.wiki_pages.create!(title: "Linked page", user: users["teach"], body: "Introduction")
  wa = wc.assignments.create!(title: wp.title, submission_types: "wiki_page", wiki_page: wp)
  wp.update_column(:assignment_id, wa.id)
  out[:wa] = wa.id
  out[:wp] = wp.id
  empty = course.quizzes.create!(title: "No questions", quiz_type: "assignment", workflow_state: "unpublished")
  out[:empty_quiz] = empty.assignment_id
  reply = DiscussionTopic.create_graded_topic!(course:, title: "With replies", user: users["teach"])
  reply.discussion_entries.create!(user: users["stu"], message: "Student response")
  out[:reply] = reply.assignment_id
  bad = course.assignments.create!(title: "Orphan checkpoint", submission_types: "none")
  bad.update_column(:has_sub_assignments, true)
  out[:bad] = bad.id
  practice = course.quizzes.create!(title: "Practice", quiz_type: "assignment", workflow_state: "unpublished")
  practice.quiz_questions.create!(question_data: { question_type: "essay_question", question_text: "Prompt", points_possible: 5 })
  out[:practice] = practice.reload.assignment_id
  practice.update_column(:quiz_type, "practice_quiz")
  root.enable_feature!(:discussion_checkpoints)
  ct = DiscussionTopic.create_graded_topic!(course:, title: "Checkpointed", user: users["teach"])
  ct.update!(reply_to_entry_required_count: 2)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC, dates: [], points_possible: 5)
  Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ct, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY, dates: [], points_possible: 5, replies_required: 2)
  ct.reload.unpublish!
  out[:checkpoints] = ct.assignment_id
  Notification.create!(name: "Checkpoints Created", category: "Due Date", delay_for: 0)
end
puts JSON.generate(out)
