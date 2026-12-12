# frozen_string_literal: true

require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

(Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES + [Quizzes::QuizSubmissionEvent]).each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end
[Quizzes::QuizSubmissionEventPartitioner, SimplyVersioned::Partitioner].each(&:process)

root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
Setting.set("allow_microfrontend_release_tag_override", "true")

def make_user(root, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One", "America/Denver")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")
sadmin, sadmin_p = make_user(root, "Site Admin")
site_admin.account_users.create!(user: sadmin)
radmin, radmin_p = make_user(root, "Root Admin")
root.account_users.create!(user: radmin)
# K-5 users of their own: `Shell::load` proxies any page for a K-5 user
k5t, k5t_p = make_user(root, "K5 Teacher")
k5s, k5s_p = make_user(root, "K5 Student")

root2 = Account.create!(name: "Other Root")
sub = root.sub_accounts.create!(name: "Sub One")

course = nil
k5 = nil
subj = nil
homeroom = nil
hidden = nil
del_course = nil
grp = nil
kid = nil
deleted_enrollment = deleted_group_page = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(name: "Course One", workflow_state: "available")
  course.update!(sis_source_id: "SIS1")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.wiki_pages.create!(title: "Plain Page", body: "<p>hi</p>", workflow_state: "active")
  course.wiki.set_front_page_url!("plain-page")
  outcome = course.created_learning_outcomes.create!(title: "Outcome One")
  course.root_outcome_group.add_outcome(outcome)

  # undelete: html and long descriptions, a deleted enrollment (not listed)
  a1 = course.assignments.create!(title: "Html Asg", description: "<p>Read <b>this</b> &amp; &#169; &nbsp;now<br/>ok</p>")
  a2 = course.assignments.create!(title: "Long Asg", description: "<p>#{"word " * 80}</p>")
  t1 = course.discussion_topics.create!(title: "Gone Topic", message: "<div>topic &#x41; &#65; body</div>")
  # distinct times: `undelete_index`'s `sort_by` is unstable on ties
  [a1, a2, t1].each_with_index { |x, i| Timecop.freeze(Time.utc(2026, 5, 4, 11, 1 + i)) { x.destroy } }
  _u3, _ = make_user(root, "Dropped Student")
  e = course.enroll_student(_u3, enrollment_state: "active")
  e.destroy
  deleted_enrollment = e.id

  grp = course.groups.create!(name: "Group One")
  grp.add_user(s1)
  kid, _ = make_user(root, "Group Kid", "Asia/Tokyo")
  course.enroll_student(kid, enrollment_state: "active")
  grp.add_user(kid)
  gp = grp.wiki_pages.create!(title: "Group Page", body: "<p>x</p>")
  gp.destroy
  deleted_group_page = gp.id

  hidden = root.courses.create!(name: "Hidden Pages", workflow_state: "available")
  hidden.enroll_student(s1, enrollment_state: "active")
  hidden.tab_configuration = [{ id: Course::TAB_PAGES, hidden: true }]
  hidden.save!
  hidden.wiki_pages.create!(title: "Secret", body: "<p>s</p>")

  del_course = root.courses.create!(name: "Deleted Course", workflow_state: "available")
  del_course.destroy

  # K-5
  k5 = root.sub_accounts.create!(name: "K5 Sub")
  k5.settings[:enable_as_k5_account] = { value: true, locked: true }
  k5.save!
  root.settings[:k5_accounts] = [k5.id]
  root.save!
  k5.enable_feature!(:intelligent_insights_modernisation) rescue nil
  subj = k5.courses.create!(name: "Math", course_code: "MATH-1", workflow_state: "available", license: "cc_by")
  subj.update_column(:default_view, "wiki")
  subj.enroll_teacher(k5t, enrollment_state: "active")
  subj.enroll_student(k5s, enrollment_state: "active")
  cat = subj.group_categories.create!(name: "Tags", non_collaborative: true)
  tag = subj.groups.create!(name: "Tag A", group_category: cat, non_collaborative: true)
  tag.add_user(s1)
  tasg = subj.assignments.create!(title: "Tagged", submission_types: "online_text_entry", points_possible: 10)
  ao = tasg.assignment_overrides.build(set: tag, title: "Tag A", workflow_state: "active")
  ao.save!(validate: false)
  # two announcements tied on their posted time
  subj.announcements.create!(title: "Ann A", message: "<p>a</p>")
  subj.announcements.create!(title: "Ann B", message: "<p>b</p>")
  homeroom = k5.courses.create!(name: "Homeroom", workflow_state: "available", homeroom_course: true, license: "cc_by_sa")
  homeroom.enroll_teacher(k5t, enrollment_state: "active")
  homeroom.enroll_student(k5s, enrollment_state: "active")
end

# outcome alignments and immersive reader: root1 provisioned, root2 a
# course's other root
root.enable_feature!(:outcome_alignment_non_scoring_content)
root.settings[:provision] = { "outcomes" => { consumer_key: "ck", jwt_secret: "sekrit", domain: "outcomes.example.com" } }
root.save!
root2.enable_feature!(:immersive_reader_wiki_pages)
root2.enable_feature!(:outcome_alignment_non_scoring_content)
xcourse = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  xcourse = root2.courses.create!(name: "Cross Root", workflow_state: "available")
  xcourse.enroll_teacher(teacher, enrollment_state: "active")
  xcourse.wiki_pages.create!(title: "Cross Page", body: "<p>x</p>")
end

# block content editor: wiki_pages#new for a student double-renders
sub.enable_feature!(:block_content_editor)
bce = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  bce = sub.courses.create!(name: "Block Course", workflow_state: "available")
  bce.enable_feature!(:block_content_editor_eap)
  bce.enroll_teacher(teacher, enrollment_state: "active")
  bce.enroll_student(s1, enrollment_state: "active")
end

# jwts refresh: tokens with the scone and autopilot workflows
# `X-Canvas-Test-Rcs-Host` signs services JWTs with the fixed test secret
rcs_secret = "astringthatisactually32byteslong"
CanvasSecurity.define_singleton_method(:services_signing_secret) { rcs_secret }
CanvasSecurity.define_singleton_method(:services_encryption_secret) { rcs_secret }
# minted at the requests' `X-Canvas-Test-Now`, or `nbf` is in the future
jwt_now = Time.utc(2026, 5, 4, 12, 0, 0)
jwt_for = lambda do |workflows, context, user = teacher|
  Timecop.freeze(jwt_now) { CanvasSecurity::ServicesJwt.for_user("www.example.com", user, workflows:, context:, symmetric: true) }
rescue => e
  "ERR #{e.class}"
end
jwts = {
  scone: jwt_for.call(["scone"], course),
  scone_group: jwt_for.call(["scone", "ui"], grp),
  autopilot: jwt_for.call(["autopilot"], root),
  autopilot_course: jwt_for.call(["autopilot", "rich_content"], course),
}
radmin_jwts = {
  autopilot: jwt_for.call(["autopilot"], root, radmin),
  scone: jwt_for.call(["scone", "rich_content"], course, radmin),
}
# refresh for another user (`new_quizzes_allow_service_jwt_refresh`)
site_admin.enable_feature!(:new_quizzes_allow_service_jwt_refresh)
other_jwts = Timecop.freeze(jwt_now) do
  {
    other: CanvasSecurity::ServicesJwt.for_user("www.example.com", s1, workflows: ["ui"], symmetric: true),
    other_masq: CanvasSecurity::ServicesJwt.for_user("www.example.com", s1, real_user: radmin, symmetric: true),
  }
end
internal_key = DeveloperKey.create!(name: "internal", internal_service: true)
plain_key = DeveloperKey.create!(name: "plain")
[internal_key, plain_key].each do |k|
  [site_admin, root].each { |a| k.developer_key_account_bindings.find_or_initialize_by(account: a).update!(workflow_state: "on") }
end
bearers = {
  radmin_internal: radmin.access_tokens.create!(developer_key: internal_key).full_token,
  radmin_plain: radmin.access_tokens.create!(developer_key: plain_key).full_token,
  teacher_internal: teacher.access_tokens.create!(developer_key: internal_key).full_token,
}

# eportfolio page comments
ep = s1.eportfolios.create!(name: "S1 Folio")
ep_cat = ep.eportfolio_categories.create!(name: "Cat One")
ep_closed = ep.eportfolio_entries.create!(name: "Closed", eportfolio_category: ep_cat, allow_comments: false)
ep_open = ep.eportfolio_entries.create!(name: "Open", eportfolio_category: ep_cat, allow_comments: true)
ep_comment = ep_open.page_comments.create!(message: "hi", user: teacher)

snips = {
  plain: Base64.encode64("<p>snippet</p>"),
  bytes: Base64.encode64("<p>\xff\xfe raw</p>".b),
  messy: "PHA+bWVz c3k8L3A+\n!!=trailing",
  partial: "PHA+cGFy",
}
snip = snips.transform_values { |d| { d:, s: Canvas::Security.hmac_sha1(d) } }

templates = []
if ENV["TEMPLATES"]
  root.enable_feature!(:block_editor)
  root.enable_feature!(:block_template_editor)
  Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
    [course, course, hidden, course].each_with_index do |context, i|
      templates << context.block_editor_templates.create!(
        name: %w[Zulu alpha Elsewhere Removed][i], description: "desc", node_tree: { "n" => i },
        editor_version: "1.0", template_type: i.zero? ? "section" : "page", thumbnail: "thumbnail",
        workflow_state: %w[unpublished active active deleted][i]
      ).id
    end
  end
  templates.pop
end

wiki23 = {}
if ENV["WIKI23"]
  root.enable_feature!(:horizon_course_setting)
  Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
    gpage = grp.wiki_pages.create!(title: "New", body: "Existing", workflow_state: "active")
    limited = grp.wiki_pages.create!(title: "Limited", body: "Hidden", workflow_state: "active")
    limited.update_column(:only_visible_to_overrides, true)
    grp.wiki.set_front_page_url!(limited.url)
    homeroom.wiki_pages.create!(title: "Intro", body: "Hello", workflow_state: "active")
    homeroom.wiki.set_front_page_url!("intro")
    pub = root.courses.create!(name: "Public", is_public: true, workflow_state: "available")
    pub.enroll_student(s1, enrollment_state: "active")
    page = pub.wiki_pages.create!(title: "Public", body: "Public", workflow_state: "active")
    mod = pub.context_modules.create!(name: "Reading")
    item = mod.add_item(id: page.id, type: "wiki_page")
    mod.save!
    restricted = pub.wiki_pages.create!(title: "Restricted", body: "Restricted", workflow_state: "active")
    restricted.update_column(:only_visible_to_overrides, true)
    pub.wiki.set_front_page_url!(restricted.url)
    career = root.courses.create!(name: "Career", is_public: true, workflow_state: "available")
    career.enroll_teacher(teacher, enrollment_state: "active")
    career.enroll_student(s1, enrollment_state: "active")
    intro = career.wiki_pages.create!(title: "Intro", body: "Intro", workflow_state: "active")
    career.wiki.set_front_page_url!(intro.url)
    career.wiki_pages.create!(title: "Restricted", workflow_state: "active", only_visible_to_overrides: true)
    career.update!(horizon_course: true)
    duration = intro.create_estimated_duration!(minutes: 10)
    private_course = root.courses.create!(name: "Private", horizon_course: true, workflow_state: "available")
    sub.disable_feature!(:horizon_course_setting)
    off = sub.courses.create!(name: "Off", is_public: true, workflow_state: "available")
    off.update_column(:horizon_course, true)
    course.enable_feature!(:study_assist)
    course.disable_feature!(:study_assist_quiz_me)
    study = course.wiki_pages.create!(title: "History", body: "Changes", workflow_state: "active")
    history = study.versions.first
    history.update_column(:yaml, { "title" => true, "url" => 12, "body" => false, "user_id" => teacher.id.to_s,
                                   "revised_at" => "2026-04-03T13:00:00-05:00" }.to_yaml)
    sub.enable_feature!(:notebook)
    bce.wiki_pages.create!(title: "Notes", body: "Notes", workflow_state: "active")
    bce.wiki.update_columns(has_no_front_page: false, front_page_url: "lost-page")
    wiki23 = { gpage: gpage.id, public: pub.id, item: item.id, career: career.id, duration: duration.id,
               private: private_course.id, off: off.id }
  end
end

context23 = {}
if ENV["CONTEXT23"]
  Timecop.freeze(Time.utc(2026, 5, 4, 11, 30)) do
    root.settings[:can_add_pronouns] = true
    root.settings[:enable_profiles] = ENV["CONTEXT23"] == "profiles"
    root.allowed_services = "+avatars"
    root.save!
    kid.update_column(:pronouns, "they_them")
    student = course.enrollments.find_by(user_id: s1.id)
    codes = ["unknown_12", "assignment_999999", "wiki_page_#{course.wiki_pages.first.id}",
             "enrollment_#{student.id}", "assignment_group_#{course.assignment_groups.first.id}"]
    (codes + 48.times.map { |i| "other#{i}:course_#{course.id}" }).each_with_index do |code, i|
      AssetUserAccess.create!(context: course, user: kid, asset_code: code, display_name: "Visit #{i}",
                              asset_category: "pages", view_score: 1, last_access: i.minutes.ago, updated_at: i.minutes.ago)
    end
    gc = course.group_categories.create!(name: "Discussion groups")
    gc.groups.create!(context: course, name: "First Group")
    gc.destroy
    other = course.groups.create!(name: "Stand alone")
    other.destroy
    ag = course.assignment_groups.create!(name: "Integration group", integration_data: { "key" => { "number" => 2 } })
    ag.destroy
    assignments = course.assignment_groups.create!(name: "Restore assignments")
    course.assignments.create!(title: "Homework", assignment_group: assignments, submission_types: "online_text_entry")
    assignments.destroy
    page = course.wiki_pages.create!(title: "Restore Me", body: "<p>A</p>", workflow_state: "active")
    page.destroy
    unit = course.context_modules.create!(name: "Unit 1")
    unit.destroy
    context23 = { actor: s1.id, gc: gc.id, other: other.id, ag: ag.id, assignments: assignments.id,
                  deleted_page: page.id, unit: unit.id, assignment: course.assignments.where(title: "Html Asg").first.id,
                  topic: course.all_discussion_topics.where(title: "Gone Topic").first.id }
  end
end

additional = {}
Timecop.freeze(Time.utc(2026, 5, 4, 11, 30)) do
  case ENV["EXTRA23"]
  when "chrome23", "privacy23"
    if ENV["EXTRA23"] == "privacy23"
      root.settings[:require_user] = true
      root.settings[:new_custom_help_links] = true
      root.settings[:custom_help_links] = [{ type: "custom", text: "Help", available_to: ["user"] }]
      root.save!
    end
    Setting.set("captcha_type", "recaptcha")
    course.assignments.create!(title: "Bad assignment", submission_types: "online_url", peer_reviews: true, workflow_state: "published")
    course.discussion_topics.create!(title: "Topic", message: "test")
    course.quizzes.create!(title: "Classic", quiz_type: "practice_quiz", workflow_state: "available")
    course.collaborations.create!(title: "Project", user: teacher)
    additional[:report] = ErrorReport.create!(message: "Example", category: "500", user: teacher, account: root).id
    Timecop.freeze(jwt_now) do
      additional[:refresh] = {
        workflows_string: { workflows: "scone" },
        workflows_hash: { workflows: { scone: true } },
        workflows_number: { workflows: [3] },
        bad_context: { context_type: "Nowhere", context_id: course.id },
        context_number: { context_type: 123 },
        global_context: { context_type: "Course", context_id: course.global_id.to_s, workflows: ["scone"] },
        bad_id: { context_type: "Course", context_id: "cant-find" },
        bad_time: { exp: "now" }
      }.transform_values do |extra|
        CanvasSecurity::ServicesJwt.generate({ sub: teacher.global_id, domain: "www.example.com" }.merge(extra), symmetric: true)
      end
    end
  when "k523", "syllabus23"
    root.enable_feature!(:account_level_mastery_scales)
    if ENV["EXTRA23"] == "syllabus23"
      role = Role.get_built_in_role("StudentEnrollment", root_account_id: root.id)
      k5.role_overrides.create!(permission: :read_announcements, role:, enabled: false)
      homeroom.update!(syllabus_body: "<p>Course plan</p>")
    end
    k5.settings[:self_enrollment] = "any"
    k5.save!
    image = subj.attachments.create!(filename: "image.png", uploaded_data: StringIO.new("course file"))
    subj.update!(image_id: image.id.to_s, banner_image_id: image.id.to_s, self_enrollment: true, open_enrollment: true)
    fake = subj.student_view_student
    homeroom.enroll_user(fake, "StudentViewEnrollment", enrollment_state: "active")
    observer, op = make_user(root, "Family")
    invited, ip = make_user(root, "Invited")
    visitor, vp = make_user(root, "Visitor")
    visitor.update_column(:locale, "es")
    [subj, homeroom].each do |c|
      c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: k5s.id)
      c.enroll_student(invited, enrollment_state: "invited")
      c.enroll_student(visitor, enrollment_state: "active")
    end
    unit = subj.context_modules.create!(name: "First")
    item = unit.add_item(id: subj.assignments.first.id, type: "assignment")
    unit.completion_requirements = [{ id: item.id, type: "must_view" }]
    unit.save!
    page = subj.wiki_pages.create!(title: "Lesson", body: "Hello", workflow_state: "active")
    subj.wiki.set_front_page_url!(page.url)
    created = k5.courses.create!(name: "Start", workflow_state: "available")
    created.enroll_teacher(k5t, enrollment_state: "active")
    created.update_column(:workflow_state, "created")
    homeroom.announcements.create!(title: "News", message: "Today")
    subj.update_column(:self_enrollment_code, nil)
    additional = { fake_p: fake.pseudonyms.first.id, observer_p: op.id, invited_p: ip.id, visitor_p: vp.id, created: created.id }
  when "messages23"
    root.allowed_services = "+avatars"
    root.save!
    topic = grp.discussion_topics.create!(title: "Visible & shared", message: "For the group", user: s1)
    topic.discussion_entries.create!(user: kid, message: "<p>First &amp; last</p>")
    topic.discussion_entries.create!(user: kid, message: "<p>Not public</p>", is_anonymous_author: true)
    locked = grp.discussion_topics.create!(title: "Locked", message: "Check visibility", user: s1)
    locked.discussion_entries.create!(user: kid, message: "Time check")
    locked.update_column(:unlock_at, 3.days.from_now)
  when "restore23"
    unit = course.context_modules.create!(name: "Unit")
    unit.add_item(id: course.wiki_pages.first.id, type: "wiki_page")
    unit.save!
    unit.destroy
    course.wiki_pages.first.update!(title: "Renamed Page")
    topic = DiscussionTopic.create_graded_topic!(course:, title: "Graded", user: teacher)
    assignment = topic.assignment
    assignment.destroy
    quiz = course.quizzes.create!(title: "Classic", quiz_type: "practice_quiz")
    quiz.destroy
    graded = course.quizzes.create!(title: "Graded quiz", quiz_type: "assignment", workflow_state: "available")
    graded.destroy
    collab = course.collaborations.create!(title: "Project", user: teacher)
    collab.destroy
    rubric = course.rubrics.create!(title: "Rubric", data: [])
    rubric.destroy
    file = course.attachments.create!(filename: "file.txt", display_name: "file.txt", uploaded_data: StringIO.new("hi"))
    file.destroy
    additional = { tagged_unit: unit.id, graded_topic: topic.id, linked_assignment: assignment.id, quiz: quiz.id,
                   graded_quiz: graded.id, collaboration: collab.id, rubric: rubric.id, file: file.id,
                   enrollment: deleted_enrollment,
                   deleted_group_page: deleted_group_page,
                   deleted_course_page: course.wiki_pages.create!(title: "Private").tap(&:destroy).id }
  end
end

puts({
  **additional, **context23, **wiki23, templates:,
  root: root.id, root2: root2.id, sub: sub.id, k5: k5.id,
  course: course.id, hidden: hidden.id, del_course: del_course.id, group: grp.id,
  subj: subj.id, homeroom: homeroom.id, xcourse: xcourse.id, bce: bce.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  sadmin_p: sadmin_p.id, radmin_p: radmin_p.id, k5t_p: k5t_p.id, k5s_p: k5s_p.id,
  snip:, jwts:, kid: kid.id, other_jwts:, bearers:, radmin_jwts:,
  ep: ep.id, ep_closed: ep_closed.id, ep_open: ep_open.id, ep_comment: ep_comment.id,
}.to_json)
