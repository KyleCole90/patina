# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w22-grading modules add_item cases.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
mod = course.context_modules.create!(name: "M1")
umod = course.context_modules.create!(name: "M2")
umod.update!(workflow_state: "unpublished")

dead_page = course.wiki_pages.create!(title: "Dead Page", body: "x")
dead_page.destroy
live_page = course.wiki_pages.create!(title: "Live Page", body: "x")

quiz = course.quizzes.create!(title: "Quiz One")
quiz.workflow_state = "available"
quiz.save!
quiz_asg = quiz.assignment || course.assignments.create!(title: "QA", submission_types: "online_quiz")
quiz.update_column(:assignment_id, quiz_asg.id) if quiz.assignment_id != quiz_asg.id

topic_asg = course.assignments.create!(title: "Graded Topic", submission_types: "discussion_topic", workflow_state: "published", points_possible: 5)
topic = topic_asg.discussion_topic || course.discussion_topics.create!(title: "Graded Topic", assignment: topic_asg)

page_asg = course.assignments.create!(title: "Page Asg", submission_types: "wiki_page", workflow_state: "unpublished")
page_for_asg = course.wiki_pages.create!(title: "Asg Page", body: "y")
page_for_asg.update_column(:assignment_id, page_asg.id)

orphan_asg = course.assignments.create!(title: "Orphan Quiz Asg", submission_types: "online_quiz", workflow_state: "published")
Quizzes::Quiz.where(assignment_id: orphan_asg.id).delete_all

# a global announcement: neither modules page renders `shared/_dashboard_messages`
AccountNotification.create!(account: root, subject: "Global", message: "Hello all", start_at: 1.day.ago, end_at: 1.day.from_now, user: teacher) unless ENV["W23_MODULES"]

fmod = course.context_modules.create!(name: "Files")
ur = course.usage_rights.create!(use_justification: "creative_commons", legal_copyright: "(C) me", license: "cc_by")
ur_att = course.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "ur.txt", display_name: "ur.txt")
ur_att.update!(usage_rights: ur)
plain_att = course.attachments.create!(uploaded_data: StringIO.new("plain"), filename: "plain.txt", display_name: "plain.txt")
fmod.add_item(type: "attachment", id: ur_att.id)
fmod.add_item(type: "attachment", id: plain_att.id)
front = course.wiki_pages.create!(title: "Home Base", body: "front", workflow_state: "active")
front.set_as_front_page!
front_tag = fmod.add_item(type: "wiki_page", id: front.id)

extra = {}
if ENV["W23_NOTICES"]
  student.update!(preferences: { send_scores_in_emails: true })
  second, = make_user(root, "Another Student")
  second.update!(locale: "fr")
  course.enroll_student(second, enrollment_state: "active")
  notices = {}
  %w[untouched graded pending posted].each do |state|
    item = course.assignments.create!(title: "Notice #{state}", workflow_state: "published", points_possible: 10,
                                      submission_types: "online_text_entry")
    item.ensure_post_policy(post_manually: true)
    item.update_column(:muted, true)
    [student, second].each do |u|
      sub = item.find_or_create_submission(u)
      unless state == "untouched"
        sub.update_columns(workflow_state: state == "pending" ? "pending_review" : "graded", score: 6, grade: "6",
                           graded_at: Time.utc(2026, 11, 24, 10), posted_at: state == "posted" ? Time.current : nil)
      end
    end
    notices[state] = item.id
  end
  work = course.assignments.create!(title: "Submit work", submission_types: "online_text_entry",
                                     points_possible: 10, workflow_state: "published")
  work.find_or_create_submission(student)
  late = course.assignments.create!(title: "Late work", submission_types: "online_text_entry", points_possible: 10,
                                     due_at: Time.utc(2026, 5, 3, 12), workflow_state: "published")
  late.find_or_create_submission(student)
  again = course.assignments.create!(title: "Try again", submission_types: "online_text_entry", points_possible: 10,
                                     workflow_state: "published")
  again.find_or_create_submission(student).update_columns(workflow_state: "submitted", body: "first", attempt: 1,
                                                          submitted_at: Time.utc(2026, 5, 4, 11), submission_type: "online_text_entry")
  notice = Notification.create!(name: "Submission Posted", category: "Grading", delay_for: 0)
  NotificationPolicy.create!(notification: notice, communication_channel: second.communication_channels.first, frequency: "daily")
  ["Submission Graded", "Submission Grade Changed"].each { |name| Notification.create!(name:, category: "Grading", delay_for: 0) }
  ["Assignment Submitted", "Assignment Submitted Late", "Assignment Resubmitted", "Group Assignment Submitted Late"].each do |name|
    Notification.create!(name:, category: "Submission", delay_for: 0)
  end
  lookup = course.assignments.create!(title: "Tool lookup", submission_types: "online_text_entry",
                                       points_possible: 10, workflow_state: "published")
  lookup.update_column(:turnitin_enabled, true)
  AssignmentConfigurationToolLookup.create!(assignment: lookup, tool_type: "Lti::MessageHandler", context_type: "Account",
                                             tool_product_code: "example", tool_resource_type_code: "code", tool_vendor_code: "example.com")
  lookup.find_or_create_submission(student).update_columns(turnitin_data: { webhook_info: { subscription_id: "old" } })
  french = root.courses.create!(name: "Cours", workflow_state: "available", locale: "fr")
  french.enroll_teacher(teacher, enrollment_state: "active")
  french.enroll_student(student, enrollment_state: "active")
  note = french.assignments.create!(title: "Examen", workflow_state: "published", points_possible: 10,
                                    submission_types: "online_text_entry")
  note.ensure_post_policy(post_manually: true)
  note.update_column(:muted, true)
  note.find_or_create_submission(student).update_columns(workflow_state: "graded", score: 7, grade: "7",
                                                        graded_at: Time.utc(2026, 5, 3, 10), posted_at: nil)
  extra = { french: french.id, note: note.id, notices:, lookup: lookup.id, work: work.id, late: late.id, again: again.id }
end
if ENV["W23_STATUS"]
  work = course.assignments.create!(title: "Work", workflow_state: "published", points_possible: 10, submission_types: "online_text_entry")
  work.find_or_create_submission(student)
  annotation = course.assignments.create!(title: "Annotate", workflow_state: "published", submission_types: "student_annotation",
                                          annotatable_attachment: plain_att)
  qs = quiz.quiz_submissions.create!(user: student, attempt: 1, workflow_state: "complete", score: 8, kept_score: 8,
                                     finished_at: Time.utc(2026, 11, 20, 12))
  quiz_asg.find_or_create_submission(student).update_columns(workflow_state: "graded", score: 8, grade: "8", posted_at: Time.current,
                                                            quiz_submission_id: qs.id, submission_type: "online_quiz")
  quiz_edges = {}
  %w[started essay pending nilscore].each do |kind|
    item = course.quizzes.create!(title: "Sync #{kind}", quiz_type: "assignment")
    item.update!(workflow_state: "available")
    a = item.assignment || course.assignments.create!(title: "Sync #{kind}", submission_types: "online_quiz", workflow_state: "published")
    item.update_columns(assignment_id: a.id)
    a.update_columns(points_possible: 10, workflow_state: "published")
    row = item.quiz_submissions.create!(user: student, attempt: 1, workflow_state: "complete", score: kind == "nilscore" ? nil : 8,
                                       kept_score: 8, finished_at: Time.utc(2026, 4, 20, 12))
    row.update_columns(workflow_state: "pending_review") if kind == "pending"
    if kind == "essay"
      row.update_columns(quiz_data: [{ "id" => 17, "question_type" => "essay_question" }],
                         submission_data: [{ question_id: 17, text: "<b>essay</b> &amp; notes" }])
      unit = course.context_modules.create!(name: "Quiz control", workflow_state: "active")
      tag = unit.add_item(type: "quiz", id: item.id)
      unit.update!(completion_requirements: [{ id: tag.id, type: "min_score", min_score: 5 }])
    end
    row.with_versioning(explicit: true, &:save!)
    raise "missing #{kind} attempt version" unless row.versions.reload.current
    row.update_columns(workflow_state: "untaken", attempt: 2, score: nil, finished_at: nil) if kind == "started"
    a.find_or_create_submission(student).update_columns(workflow_state: "graded", score: 8, grade: "8", posted_at: Time.current,
                                                        quiz_submission_id: row.id, submission_type: "online_quiz")
    quiz_edges[kind] = a.id
  end
  periods = GradingPeriodGroup.create!(course:)
  period = periods.grading_periods.create!(title: "Legacy", start_date: 5.days.ago, end_date: 5.days.from_now)
  course.create_late_policy!(late_submission_deduction_enabled: true, late_submission_deduction: 5, late_submission_interval: "day")
  group = quiz.quiz_groups.create!(name: "One", pick_count: 1, question_points: 2)
  extra = { group: group.id, qs: qs.id, quiz_edges:, period: period.id, work: work.id, annotation: annotation.id }
end
if ENV["W23_MODULES"]
  _, outsider_p = make_user(root, "Outside User")
  empty = root.courses.create!(name: "No Wiki", workflow_state: "available", default_view: "modules")
  empty.enroll_teacher(teacher, enrollment_state: "active")
  empty.enroll_student(student, enrollment_state: "active")
  empty.context_modules.create!(name: "Empty")
  raise "expected no wiki" if empty.reload.wiki_id
  course.update_column(:default_view, "modules")
  root.disable_feature!(:modules_page_rewrite)
  Account.site_admin.disable_feature!(:permanent_page_links)
  sub = root.sub_accounts.create!(name: "K5")
  sub.settings[:enable_as_k5_account] = { value: true, locked: true }
  root.settings[:k5_accounts] = [sub.id]
  root.save!
  sub.save!
  subject = sub.courses.create!(name: "Science", workflow_state: "available")
  kt, kt_p = make_user(root, "K5 Teacher")
  ks, ks_p = make_user(root, "K5 Student")
  subject.enroll_teacher(kt, enrollment_state: "active")
  subject.enroll_student(ks, enrollment_state: "active")

  lock_course = root.courses.create!(name: "Lock dates", workflow_state: "available")
  lock_course.enroll_teacher(teacher, enrollment_state: "active")
  lock_course.enroll_student(student, enrollment_state: "active")
  lock_mod = lock_course.context_modules.create!(name: "Locks")
  lock_course.context_modules.create!(name: "Other")
  a = lock_course.assignments.create!(title: "Work", workflow_state: "published")
  q = lock_course.quizzes.create!(title: "Quiz", workflow_state: "available", quiz_type: "practice_quiz")
  t = lock_course.discussion_topics.create!(title: "Forum", workflow_state: "active")
  w = lock_course.wiki_pages.create!(title: "Notes", workflow_state: "active")
  tags = { assignment: a, quiz: q, discussion_topic: t, wiki_page: w }.to_h do |type, obj|
    tag = lock_mod.add_item(type: type.to_s, id: obj.id)
    obj.assignment_overrides.create!(set: lock_course.default_section, unlock_at: Time.utc(2026, 5, 4, 12, 30), unlock_at_overridden: true)
    [type, tag.id]
  end
  paths = root.courses.create!(name: "Paths", workflow_state: "available")
  paths.conditional_release = true
  paths.save!
  paths.enroll_teacher(teacher, enrollment_state: "active")
  paths.enroll_student(student, enrollment_state: "active")
  paths_mod = paths.context_modules.create!(name: "Paths module")
  selections = {}
  %w[locked choice processing].each do |state|
    source = paths.assignments.create!(title: "Source & #{state}", points_possible: 10, workflow_state: "published")
    source_tag = paths_mod.add_item(type: "assignment", id: source.id)
    rule = paths.conditional_release_rules.create!(trigger_assignment: source)
    range = rule.scoring_ranges.create!(lower_bound: 0.5, upper_bound: 1.0)
    (state == "choice" ? 2 : 1).times do |i|
      target = paths.assignments.create!(title: "Target #{state} #{i}", workflow_state: "published")
      set = range.assignment_sets.create!
      set.assignment_set_associations.create!(assignment: target)
      if state == "choice"
        paths_mod.add_item(type: "assignment", id: target.id)
        selections[i] = [source_tag.id, set.id]
        if i == 1
          ConditionalRelease::AssignmentSetAction.create_from_sets([set], [], student_id: student.id, source: "select_assignment_set")
          target.assignment_overrides.create!(set_type: "ADHOC", assignment_override_students: [
            AssignmentOverrideStudent.new(assignment: target, user_id: student.id, no_enrollment: false)
          ])
        end
      end
    end
    next if state == "locked"

    source.find_or_create_submission(student).update_columns(workflow_state: "graded", score: 8, grade: "8", posted_at: Time.current)
  end
  root.enable_feature!(:scheduled_page_publication)
  root.enable_feature!(:modules_perf)
  publish_mod = paths.context_modules.create!(name: "Publish pages", workflow_state: "unpublished")
  paths.wiki_pages.create!(title: "Duplicate", body: "first", workflow_state: "active")
  paths.wiki_pages.create!(title: "Duplicate-2", body: "second", workflow_state: "active")
  pa = paths.assignments.create!(title: "Graded reading", submission_types: "wiki_page", workflow_state: "unpublished")
  graded = paths.wiki_pages.create!(title: "Graded reading", body: "graded", workflow_state: "unpublished", assignment: pa)
  scheduled = paths.wiki_pages.create!(title: "Scheduled", workflow_state: "unpublished")
  scheduled.update_column(:publish_at, Time.utc(2028, 1, 1))
  graded_tag = publish_mod.add_item(type: "wiki_page", id: graded.id)
  scheduled_tag = publish_mod.add_item(type: "wiki_page", id: scheduled.id)
  tool = paths.context_external_tools.create!(name: "Tool", consumer_key: "k", shared_secret: "s",
                                              url: "https://tool.example.com/launch", privacy_level: "public")
  tool_tag = paths_mod.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "T")
  tool_tag.update_column(:workflow_state, "active")
  url_tag = paths_mod.add_item(type: "external_url", url: "https://example.com/page", title: "Link")
  paths_mod.add_item(type: "external_url", url: "https://example.com/after", title: "After")
  key = DeveloperKey.create!(account: root, name: "Key", is_lti_key: true, public_jwk_url: "https://third.example.com/jwks",
                             oidc_initiation_url: "https://third.example.com/login", redirect_uris: ["https://third.example.com/launch"])
  key.developer_key_account_bindings.first_or_create!(account: root).update!(workflow_state: "on")
  tool13 = paths.context_external_tools.create!(name: "Third", consumer_key: "k", shared_secret: "s", developer_key: key,
                                               lti_version: "1.3", url: "https://third.example.com/launch")
  2.times do |i|
    paths.context_external_tools.create!(name: "Tie #{i}", consumer_key: "tie#{i}", shared_secret: "s", domain: "tie.example.com")
  end
  proxy_key = DeveloperKey.create!(name: "Proxy", redirect_uri: "http://www.example.com/redirect", vendor_code: "com.pt")
  family = Lti::ProductFamily.create!(vendor_code: "com.pt", product_code: "abc", vendor_name: "acme", root_account: root, developer_key: proxy_key)
  proxy = Lti::ToolProxy.create!(context: root, guid: SecureRandom.uuid, shared_secret: "abc", product_family: family, product_version: "1",
                                 workflow_state: "active", lti_version: "1", name: "Proxy", subscription_id: nil,
                                 raw_data: { "enabled_capability" => [], "tool_profile" => { "product_instance" => { "product_info" => { "product_name" => { "default_value" => "Proxy" } } } } })
  handler = Lti::ResourceHandler.create!(resource_type_code: "code", name: "Handler", tool_proxy: proxy)
  message = Lti::MessageHandler.create!(message_type: "basic-lti-launch-request", launch_path: "https://lti2.example.com/launch",
                                        resource_handler: handler, tool_proxy: proxy)
  Lti::ToolProxyBinding.create!(context: root, tool_proxy: proxy, enabled: true)
  stream_mod = paths.context_modules.create!(name: "Forum", workflow_state: "unpublished")
  forum = paths.discussion_topics.create!(title: "Project forum", user: teacher, workflow_state: "active")
  stream_mod.add_item(type: "discussion_topic", id: forum.id)
  public_course = root.courses.create!(name: "Public", workflow_state: "available", is_public: true)
  public_mod = public_course.context_modules.create!(name: "Public module")
  legacy = public_course.quizzes.create!(title: "Quiz", workflow_state: "available", quiz_type: "practice_quiz")
  legacy_tag = public_mod.add_item(type: "quiz", id: legacy.id)
  legacy_tag.update_column(:content_type, "Quiz")
  paced = root.courses.create!(name: "Paced", workflow_state: "available")
  paced.update!(enable_course_paces: true)
  paced.enroll_teacher(teacher, enrollment_state: "active")
  paced.enroll_student(student, enrollment_state: "active")
  pm = paced.context_modules.create!(name: "Paced module")
  pa = paced.assignments.create!(title: "Paced work", workflow_state: "published", points_possible: 5)
  pt = pm.add_item(type: "assignment", id: pa.id)
  pace = paced.course_paces.create!(workflow_state: "active", published_at: Time.utc(2026, 4, 1))
  pace.course_pace_module_items.find_or_create_by!(module_item: pt) { |item| item.duration = 2 }
  pa.assignment_overrides.create!(set: paced.default_section, due_at_overridden: true, due_at: Time.utc(2026, 5, 1))
  paced.create_late_policy!(late_submission_deduction_enabled: true, late_submission_deduction: 5, late_submission_interval: "day")
  pm.assignment_overrides.create!(set: paced.default_section)
  assets = root.courses.create!(name: "Publish module assets", workflow_state: "available")
  assets.enroll_teacher(teacher, enrollment_state: "active")
  assets.enroll_student(student, enrollment_state: "active")
  asset_tags = {}
  [true, false].each do |published|
    asset_mod = assets.context_modules.create!(name: "Assets #{published}")
    file = assets.attachments.create!(uploaded_data: StringIO.new("plain"), filename: "plain.txt", display_name: "plain.txt")
    file.update!(locked: !published)
    topic_item = assets.discussion_topics.create!(title: "Topic", user: teacher, workflow_state: published ? "active" : "unpublished")
    test_item = assets.quizzes.create!(title: "Practice", workflow_state: published ? "available" : "created", quiz_type: "practice_quiz")
    simple = assets.assignments.create!(title: "Assign", workflow_state: published ? "published" : "unpublished", points_possible: 3)
    { assignment: simple, attachment: file, discussion_topic: topic_item, quiz: test_item }.each do |type, content|
      tag = asset_mod.add_item(type: type.to_s, id: content.id)
      asset_tags["#{type} #{published}"] = [asset_mod.id, tag.id, !published]
    end
    asset_mod.update_column(:workflow_state, "unpublished") unless published
  end
  copy_mod = paths.context_modules.create!(name: "Links and requirements")
  copy_mod.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Tool")
  link = copy_mod.add_item(type: "external_url", url: "https://example.com", title: "External")
  copy_mod.update!(completion_requirements: [{ id: link.id, type: "must_view" }])
  cross = course.context_modules.create!(name: "Asset links")
  raw_tags = {}
  { page: page_asg, topic: topic_asg, quiz: quiz_asg }.each do |kind, asset|
    tag = cross.add_item(type: "assignment", id: asset.id)
    tag.update_columns(content_type: "Assignment", content_id: asset.id)
    raw_tags[kind] = tag.id
  end
  rubric_mod = course.context_modules.create!(name: "Rubric links")
  rubric_work = course.assignments.create!(title: "With rubric", points_possible: 5)
  rubric_tag = rubric_mod.add_item(type: "assignment", id: rubric_work.id)
  rubric = Rubric.create!(context: course, title: "Shared grading rubric", points_possible: 5,
                          data: [{ id: "crit", description: "Quality", points: 5,
                                   ratings: [{ id: "full", description: "Full", points: 5 }] }])
  outcome = course.created_learning_outcomes.create!(title: "Criterion", short_description: "Criterion")
  course.root_outcome_group.add_outcome(outcome)
  outcome.align(rubric, course)
  rubric.associate_with(rubric_work, course, purpose: "grading", use_for_grading: true, hide_score_total: true)
  root.enable_feature!(:discussion_checkpoints)
  cp_asg = course.assignments.create!(title: "Checkpoint discussion", submission_types: "discussion_topic", points_possible: 4)
  cp_topic = cp_asg.discussion_topic || course.discussion_topics.create!(title: "Checkpoint discussion", assignment: cp_asg)
  %w[reply_to_topic reply_to_entry].each do |label|
    Checkpoints::DiscussionCheckpointCreatorService.call(
      discussion_topic: cp_topic, checkpoint_label: label, points_possible: 2,
      dates: [{ type: "everyone", due_at: Time.utc(2026, 5, 1) }], replies_required: 2, updating_user: teacher
    )
  end
  Checkpoints::SectionOverrideCreatorService.call(
    checkpoint: cp_asg.reload.sub_assignments.first,
    override: { set_id: course.default_section.id, due_at: Time.utc(2026, 5, 2) }
  )
  cp_tag = cross.add_item(type: "discussion_topic", id: cp_topic.id)
  extra = { rubric_tag: rubric_tag.id, rubric_mod: rubric_mod.id, cp_tag: cp_tag.id, files_mod: fmod.id, copy_mod: copy_mod.id, cross: cross.id, raw_tags:, assets: assets.id, asset_tags:, selections:, paced: paced.id, pm: pm.id, pt: pt.id, stream_mod: stream_mod.id, forum: forum.id, message: message.id, tool13: tool13.id, url_tag: url_tag.id, publish_mod: publish_mod.id, graded_tag: graded_tag.id, scheduled_tag: scheduled_tag.id, tool_tag: tool_tag.id,
            public_course: public_course.id, legacy_tag: legacy_tag.id, paths: paths.id, paths_mod: paths_mod.id, empty: empty.id, outsider_p: outsider_p.id, graded_page: page_for_asg.id, subject: subject.id,
            kt_p: kt_p.id, ks_p: ks_p.id, lock_course: lock_course.id, tags: }
end

puts({ front_tag: front_tag.id, root: root.id, course: course.id, mod: mod.id, umod: umod.id, teacher: teacher.id, teacher_p: teacher_p.id,
       student: student.id, student_p: student_p.id, dead_page: dead_page.id, live_page: live_page.id,
       quiz: quiz.id, quiz_asg: quiz_asg.id, topic_asg: topic_asg.id, topic: topic.id, page_asg: page_asg.id,
       orphan_asg: orphan_asg.id }.merge(extra).to_json)
