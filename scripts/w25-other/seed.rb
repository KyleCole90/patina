# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w25-other gate 1 cases. GATE_VARIANT picks
# the external-service configuration (see `variant` below).
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

variant = ENV.fetch("GATE_VARIANT", "")
root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

sa, sa_p = make_user(root, "Site Admin")
site_admin.account_users.create!(user: sa)
admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
importer, = make_user(root, "AB Importer")
site_admin.account_users.create!(user: importer)
plain, = make_user(root, "No Rights")

# AcademicBenchmark (fakes.py: partner key `abkey`)
ab = { partner_id: "abid", partner_key: "abkey" }
ab[:partner_id] = "ab500" if variant == "ab500"
ab[:partner_id] = "abnull" if variant == "abnull"
ab[:partner_key] = "wrong" if variant == "abbadsig"
ab[:partner_key] = "" if variant == "abnokey"
unless variant == "abnone"
  ps = PluginSetting.new(name: "academic_benchmark_importer")
  ps.posted_settings = ab
  ps.disabled = true if variant == "abdisabled"
  ps.save!
  if variant == "abnoworker"
    conn.execute("UPDATE public.plugin_settings SET settings = #{conn.quote({ partner_id: "abid", partner_key: "abkey" }.with_indifferent_access.to_yaml)} WHERE id = #{ps.id}")
  end
  if variant == "absymbols"
    conn.execute("UPDATE public.plugin_settings SET settings = #{conn.quote({ partner_id: "abid", partner_key: "abkey", worker: "CCWorker" }.to_yaml)} WHERE id = #{ps.id}")
  end
end
uid = { "abnouser" => nil, "abbaduser" => "999999", "abnoright" => plain.id.to_s, "abjunkuser" => "x#{importer.id}" }.fetch(variant, importer.id.to_s)
Setting.set("academic_benchmark_migration_user_id", uid) if uid
old_cm = ContentMigration.create!(context: site_admin, user: importer, root_account_id: 0, workflow_state: "imported",
                                  migration_settings: { migration_type: "academic_benchmark_importer" })

# Outcomes Service (fakes.py `outcomes.fake.test`). Variants: os (results
# flag), osalign (alignment-summary flag only), osdown (500s), ospages
# (two alignment pages), osnone (no provision), osext (plain external tool
# assignments: OS alignments without OS results).
os = {}
if variant.start_with?("os")
  require "net/http"
  unless variant == "osnone"
    root.settings[:provision] = { "outcomes" => { consumer_key: "ck", jwt_secret: "secret", domain: "outcomes.fake.test" } }
    root.save!
  end
  if variant == "osalign" || variant == "ospages"
    root.enable_feature!(:outcome_alignment_summary_with_new_quizzes)
  else
    root.enable_feature!(:outcome_service_results_to_canvas)
    root.enable_feature!(:outcome_alignment_summary_with_new_quizzes)
  end
  course = Course.create!(account: root, name: "OS Course", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, student_p = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  o1 = LearningOutcome.create!(context: course, short_description: "O1", title: "O1")
  o2 = LearningOutcome.create!(context: course, short_description: "O2", title: "O2")
  course.root_outcome_group.add_outcome(o1)
  course.root_outcome_group.add_outcome(o2)
  classic = course.assignments.create!(title: "Classic", points_possible: 3)
  o1.align(classic, course)
  # outcome_service_results_to_canvas is locked on, so a quiz_lti assignment
  # sends results through OS; osext's plain external tool keeps them in
  # Canvas while OS still reports the external alignments.
  tool_name = (variant == "osext") ? "Other Tool" : "Quizzes 2"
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
      { external_id: o2.id.to_s, alignments: [aq.(nq2.id, "item9", "quizzes.item")] },
      { external_id: o2.id, alignments: [aq.(nq.id, "artx")] },
    ],
    results: [
      { external_outcome_id: o1.id, associated_asset_id: nq2.id.to_s, artifact_id: "art2", artifact_type: "quizzes.quiz",
        user_uuid: student.uuid, points: 2, points_possible: 3, submitted_at: "2026-05-01T00:00:00Z",
        attempts: [{ submitted_at: "2026-05-01T00:00:00Z", metadata: { question_metadata: [{ quiz_item_id: "qi9", points: 1 }] } }] },
      { external_outcome_id: o2.id, associated_asset_id: nq.id.to_s, artifact_id: "artz", artifact_type: "quizzes.quiz",
        user_uuid: student.uuid, points: 1, points_possible: 3, submitted_at: "2026-05-02T00:00:00Z",
        attempts: [{ created_at: "2026-05-02T00:00:00Z", metadata: "{\"quiz_metadata\":{}}" }] },
    ],
    alignments_pages: variant == "ospages" ? 2 : 1,
    status: variant == "osdown" ? 500 : 200,
  }
  Net::HTTP.post(URI("http://outcomes.fake.test/__state"), state.to_json, "Content-Type" => "application/json")
  os = { course: course.id, student: student.id, student_p: student_p.id, o1: o1.id, o2: o2.id, nq: nq.id, classic: classic.id }
end

# Accessibility checker past Ruby's stack: walk_dom_tree overflows with an
# img leaf deeper than ~1005 divs, the fix preview's traverse past 1011.
a11y = {}
if variant == "a11y_fixes"
  root.enable_feature!(:a11y_checker_ga1)
  body = '<img src="cat.png">'
  course = Course.create!(account: root, name: "A11y", workflow_state: "available", syllabus_body: body)
  course.enroll_teacher(teacher, enrollment_state: "active")
  root.enable_feature!(:syllabus_versioning)
  assignment = course.assignments.create!(title: "Discussion", submission_types: "discussion_topic", points_possible: 5)
  topic = course.discussion_topics.create!(title: "Discussion", message: body, assignment:)
  issues = { syllabus: { is_syllabus: true }, graded: { context: topic } }.transform_values do |attributes|
    scan = AccessibilityResourceScan.create!(course:, issue_count: 1, **attributes)
    AccessibilityIssue.create!(course:, accessibility_resource_scan: scan, rule_type: "img-alt",
                               node_path: ".//img", **attributes).id
  end
  os = { course: course.id, issues:, plain_p: plain.pseudonyms.first.id }
elsif variant.start_with?("a11y")
  root.enable_feature!(:a11y_checker_ga1)
  course = Course.create!(account: root, name: "A11y", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  deep = ->(n, leaf) { ("<div>" * n) + leaf + ("</div>" * n) }
  pages = { "img1004" => deep[1004, "<img src=a.png>"], "img1006" => deep[1006, "<img src=a.png>"],
            "txt1010" => deep[1010, "x"], "txt1011" => deep[1011, "x"],
            "img1011" => deep[1011, "<img src=a.png>"], "img1012" => deep[1012, "<img src=a.png>"] }
  pages = (990..1003).to_h { |n| ["img#{n}", deep[n, "<img src=a.png>"]] } if variant == "a11yimg"
  pages = { "img200" => deep[200, "<img src=a.png>"], "img300" => deep[300, "<img src=a.png>"] } if variant == "a11ylong"
  a11y = { course: course.id, pages: pages.to_h { |k, body| [k, course.wiki_pages.create!(title: k, body:).id] } }
  # cp25: node paths over accessibility_issues.node_path's 1024 chars (Rails
  # rescues the insert into a failed scan), in each scanned resource type
  if variant == "a11ylong"
    course.update!(syllabus_body: deep[300, "<img src=a.png>"])
    c2 = Course.create!(account: root, name: "A11y 2", workflow_state: "available", syllabus_body: deep[200, "<img src=a.png>"])
    c2.enroll_teacher(teacher, enrollment_state: "active")
    a11y[:course2] = c2.id
    a11y[:assignments] = { "img200" => deep[200, "<img src=a.png>"], "img300" => deep[300, "<img src=a.png>"] }
                         .to_h { |k, d| [k, course.assignments.create!(title: k, description: d).id] }
    a11y[:announcements] = { "img300" => course.announcements.create!(title: "a300", message: deep[300, "<img src=a.png>"]).id }
    a11y[:topics] = { "img300" => course.discussion_topics.create!(title: "t300", message: deep[300, "<img src=a.png>"]).id }
  end
end

if %w[wiki_notice summary].include?(variant)
  course = Course.create!(account: root, name: "Notifications", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  page = course.wiki_pages.create!(title: "HTML and Course_ID", body: "Original", workflow_state: "active")
  page.update_column(:created_at, Time.utc(2026, 1, 1))
  notice = Notification.create!(name: "Updated Wiki Page", category: "Course Content", delay_for: 120)
  if variant == "summary"
    student.email_channel.notification_policies.find_or_initialize_by(notification: notice).update!(frequency: "daily")
    group = course.groups.create!(name: "Readers", workflow_state: "available")
    ["New Context Group Membership", "New Context Group Membership Invitation", "New Announcement", "Announcement Created By You", "New Discussion Topic", "New Event Created", "Event Date Changed"].each do |name|
      notice = Notification.create!(name:, category: "Course Content", delay_for: 120)
      [student, teacher].each do |user|
        user.email_channel.notification_policies.find_or_initialize_by(notification: notice).update!(frequency: "daily")
      end
    end
  else
    student.email_channel.notification_policies.find_or_initialize_by(notification: notice).update!(frequency: "immediately")
  end
  os = { course: course.id, page: page.url, group: group&.id, student: student.id, plain_p: plain.pseudonyms.first.id }
end

if variant.start_with?("notify_grade")
  course = Course.create!(account: root, name: "Grading", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  assignment = course.assignments.create!(title: "Essay", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
  notice = Notification.create!(name: "Submission Graded", category: "Grading", delay_for: 120)
  Setting.set("max_messages_per_day_per_user", "0") if variant == "notify_grade_limit"
  students = %w[default course account disabled bounce roots nickname push slack].to_h do |kind|
    student, = make_user(root, "Student #{kind}")
    course.enroll_student(student, enrollment_state: "active")
    assignment.submit_homework(student, body: "Example", submission_type: "online_text_entry")
    channel = student.email_channel
    case kind
    when "course", "account"
      channel.notification_policy_overrides.create!(context: root, notification: notice, frequency: "weekly")
      channel.notification_policy_overrides.create!(context: course, notification: notice, frequency: "daily") if kind == "course"
    when "disabled"
      NotificationPolicyOverride.enable_for_context(student, course, enable: false)
    when "bounce"
      channel.update_column(:bounce_count, 1)
    when "roots"
      channel.update_column(:root_account_ids, [])
    when "nickname"
      student.set_preference(:course_nicknames, course.id, "My Course")
    when "push", "slack"
      other = student.communication_channels.create!(path: "channel-#{kind}", path_type: kind, workflow_state: "active")
      other.notification_policies.find_or_initialize_by(notification: notice).update!(frequency: "immediately")
    end
    [kind, student.id]
  end
  os = { course: course.id, assignment: assignment.id, students:, plain_p: plain.pseudonyms.first.id }
end

if variant == "quiz_destroy"
  course = Course.create!(account: root, name: "Quiz deletion", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, student_p = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  quizzes = %w[plain points duplicate topic].to_h do |kind|
    quiz = course.quizzes.create!(title: kind, quiz_type: "assignment")
    quiz.quiz_questions.create!(position: 1, saving_user: teacher,
                                question_data: { question_type: "essay_question", question_text: "Essay", points_possible: 2 })
    quiz.generate_quiz_data
    quiz.publish!
    assignment = quiz.assignment
    if kind == "topic"
      course.discussion_topics.create!(title: "Linked topic", message: "Topic").update_column(:assignment_id, assignment.id)
    elsif kind != "plain"
      rubric = course.rubrics.create!(title: kind, points_possible: 10)
      link = RubricAssociation.create!(context: course, rubric:, association_object: assignment, purpose: "grading")
      if kind == "duplicate"
        other = course.rubrics.create!(title: "Other", points_possible: 2)
        RubricAssociation.insert_all!([link.attributes.except("id").merge("rubric_id" => other.id)])
      else
        rubric.update_column(:points_possible, 10)
        link.update_column(:use_for_grading, true)
      end
    end
    [kind, quiz.id]
  end
  os = { course: course.id, student_p: student_p.id, quizzes: }
end

if variant.start_with?("vericite")
  plugin = PluginSetting.new(name: "vericite")
  plugin.posted_settings = { host: "vericite.fake.test", account_id: "gate", shared_secret: "gate-key",
                             show_preliminary_score: false }
  plugin.save!
  course = Course.create!(account: root, name: "VeriCite", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, student_p = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  a = course.assignments.create!(title: "Essay", submission_types: "online_text_entry", points_possible: 10)
  sub = a.submit_homework(student, body: "Example", submission_type: "online_text_entry")
  asset = { object_id: "essay", similarity_score_time: 123, similarity_score: 15, state: "acceptable", status: "scored" }
  sub.update_columns(posted_at: Time.now.utc, turnitin_data: { provider: :vericite, sub.asset_string => asset })
  require "net/http"
  Net::HTTP.post(URI("http://vericite.fake.test/__state"),
                 { user: student.id.to_s, assignment: a.id, variant: }.to_json)
  os = { course: course.id, student: student.id, student_p: student_p.id, assignment: a.id, plain_p: plain.pseudonyms.first.id }
end

if variant == "turnitin"
  root.settings[:enable_turnitin] = true
  root.turnitin_account_id = "gate"
  root.turnitin_shared_secret = "gate-key"
  root.turnitin_host = "api.turnitin.fake.test"
  root.save!
  course = Course.create!(account: root, name: "TII Course", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  repairs = %w[md5 error2305 course create update pending].to_h do |kind|
    a = course.assignments.create!(title: kind, submission_types: "online_text_entry", points_possible: 10)
    s = a.submit_homework(student, body: "Example", submission_type: "online_text_entry")
    settings = Turnitin::Client.default_assignment_turnitin_settings
    settings[:error] = "MD5 not authenticated" if kind == "md5"
    settings[:error] = "2305" if kind == "error2305"
    a.update_columns(turnitin_settings: settings, turnitin_enabled: true)
    error = { "course" => 204, "create" => 206, "update" => 419 }[kind]
    data = { status: "error", (kind == "course" ? :student_error : :assignment_error) => { error_code: error } }
    s.update_columns(updated_at: Time.utc(2026, 5, 1), turnitin_data: data)
    if kind == "pending"
      text = "--- \n:last_processed_attempt: 1\nattachment_12345678: \n  :status: pending\n  :object_id: \"123456789\"\n"
      conn.execute("UPDATE public.submissions SET turnitin_data = #{conn.quote(text)} WHERE id = #{s.id}")
    end
    [kind, a.id]
  end
  os = { repairs: }
end

if variant == "tii_attachment"
  course = Course.create!(account: root, name: "TII Course", workflow_state: "available")
  student, = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  tool = course.context_external_tools.create!(name: "TII", consumer_key: "test", shared_secret: "secret",
                                               url: "https://api.turnitin.fake.test/launch")
  a = course.assignments.create!(title: "Tool", submission_types: "external_tool", points_possible: 10)
  a.create_external_tool_tag!(content: tool, url: tool.url)
  sub = a.submissions.find_or_create_by!(user: student)
  data = {}
  attachments = %w[file missing broken].to_h do |name|
    att = course.attachments.create!(uploaded_data: StringIO.new("before"), filename: "#{name}.txt", display_name: "#{name}.txt")
    data[att.asset_string] = { outcome_response: { "outcomes_tool_placement_url" => "https://api.turnitin.fake.test/placement/#{name}" } }
    [name, att.id]
  end
  sub.update_column(:turnitin_data, data)
  os = { submission: sub.id, attachments: }
end

if variant.start_with?("module_publish")
  course = Course.create!(account: root, name: "Completion", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, student_p = make_user(root, "Student One")
  other, = make_user(root, "Student Two")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(other, enrollment_state: "active")
  if variant == "module_publish_graded"
    assignment = course.assignments.create!(title: "Work", points_possible: 10, workflow_state: "published")
    assignment.grade_student(student, grade: "8", grader: teacher)
    assignment.grade_student(other, grade: "9", grader: teacher)
  end
  page = course.wiki_pages.create!(title: "End", body: "End", workflow_state: "active")
  mod = course.context_modules.create!(name: "Last module", position: 1, workflow_state: "active")
  tag = mod.add_item(type: "wiki_page", id: page.id)
  mod.update!(completion_requirements: [{ id: tag.id, type: "must_mark_done" }], publish_final_grade: true)
  plugin = PluginSetting.find_or_initialize_by(name: "grade_export")
  plugin.disabled = false
  plugin.settings = Canvas::Plugin.find!("grade_export").default_settings.merge(
    format_type: "instructure_csv", publish_endpoint: (variant == "module_publish_bad" ? "" : "http://outcomes.fake.test/grade_export"),
    wait_for_success: "yes", success_timeout: "600"
  )
  plugin.save!
  Rails.cache.clear
  MultiCache.reset
  os = { course: course.id, student_p: student_p.id, item: tag.id, mod: mod.id, plain_p: plain.pseudonyms.first.id }
end

if variant == "comments_pdf"
  course = Course.create!(account: root, name: "Writing", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student, student_p = make_user(root, "Student One")
  course.enroll_student(student, enrollment_state: "active")
  pdf = { ascii: "Good work", latin: "Café – résumé", cjk: "Hello 世界 こんにちは", other: "Δοκιμή שלום مرحبا", emoji: "Great 😀" }.transform_values do |body|
    assignment = course.assignments.create!(title: "Essay", workflow_state: "published", submission_types: "online_text_entry")
    submission = assignment.submit_homework(student, submission_type: "online_text_entry", body: "Writing")
    submission.add_comment(author: teacher, comment: body)
    submission.id
  end
  os = { pdf:, student_p: student_p.id }
end

if variant.start_with?("jwt_config")
  course = Course.create!(account: root, name: "Tokens", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  assignment = course.assignments.create!(title: "Essay", workflow_state: "published", submission_types: "online_text_entry")
  topic = course.discussion_topics.create!(title: "Discussion", message: "Body", workflow_state: "active", user: teacher)
  mod = course.context_modules.create!(name: "Reading", workflow_state: "active")
  os = { course: course.id, assignment: assignment.id, topic: topic.id, mod: mod.id, plain_p: plain.pseudonyms.first.id }
end

if %w[rescue_body blackout_dates].include?(variant)
  course = Course.create!(account: root, name: "Reports", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  os = { course: course.id, plain_p: plain.pseudonyms.first.id }
end

if variant == "historical_dates"
  course = Course.create!(account: root, name: "Dates", workflow_state: "available", enable_course_paces: true, time_zone: "UTC")
  course.enroll_teacher(teacher, enrollment_state: "active")
  cm = course.context_modules.create!(name: "Module", workflow_state: "active")
  assignment = course.assignments.create!(title: "Essay", workflow_state: "published")
  tag = cm.add_item(type: "assignment", id: assignment.id)
  blackout = course.blackout_dates.create!(start_date: "-0002-01-01", end_date: "-0002-01-02", event_title: "BCE")
  course.blackout_dates.create!(start_date: "294276-01-01", end_date: "294276-01-02", event_title: "Future")
  enrollment = course.teacher_enrollments.first
  enrollment.update_column(:last_attended_at, Time.utc(262143, 1, 1))
  os = { course: course.id, plain_p: plain.pseudonyms.first.id, tag: tag.id, blackout: blackout.id,
         teacher: teacher.id, enrollment: enrollment.id }
end

if variant == "bad_zone"
  root.update_column(:default_time_zone, "Pacific Time (US & Canada)")
  conn.execute("UPDATE public.users SET time_zone = 'Nowhere/Unknown' WHERE id = #{teacher.id}")
end

if variant.start_with?("jwks")
  Setting.set("dynamic_settings:store/canvas/lti-keys/jwk-present.json", '{"kty":bad}')
  Setting.set("dynamic_settings:store/canvas/services-jwt/jwk-present.json", '{"n":')
  Setting.set("public_jwk_cache_age_in_seconds", variant.delete_prefix("jwks_"))
end

puts({ root: root.id, site_admin: site_admin.id, sa: sa.id, sa_p: sa_p.id, admin_p: admin_p.id,
       teacher_p: teacher_p.id, importer: importer.id, old_cm: old_cm.id, a11y:, **os }.to_json)
