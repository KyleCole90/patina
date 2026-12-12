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

  grp = course.groups.create!(name: "Group One")
  grp.add_user(s1)
  kid, _ = make_user(root, "Group Kid", "Asia/Tokyo")
  course.enroll_student(kid, enrollment_state: "active")
  grp.add_user(kid)
  gp = grp.wiki_pages.create!(title: "Group Page", body: "<p>x</p>")
  gp.destroy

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

puts({
  root: root.id, root2: root2.id, sub: sub.id, k5: k5.id,
  course: course.id, hidden: hidden.id, del_course: del_course.id, group: grp.id,
  subj: subj.id, homeroom: homeroom.id, xcourse: xcourse.id, bce: bce.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id,
  sadmin_p: sadmin_p.id, radmin_p: radmin_p.id, k5t_p: k5t_p.id, k5s_p: k5s_p.id,
  snip:, jwts:, kid: kid.id, other_jwts:, bearers:, radmin_jwts:,
  ep: ep.id, ep_closed: ep_closed.id, ep_open: ep_open.id, ep_comment: ep_comment.id,
}.to_json)
