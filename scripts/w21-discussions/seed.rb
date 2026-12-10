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
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
root.enable_feature!(:allow_attachment_association_creation)
root.enable_feature!(:file_association_access)
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
_outsider, outsider_p = make_user(root, "Out Sider")

course = nil
pub_course = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(
    name: "Course One",
    workflow_state: "available",
    syllabus_body: '<p><img class="equation_image" alt="x+1" src="/equation_images/x"><span class="hidden-readable">stale</span></p><p><a href="/media_objects/mid_studio_1" class="instructure_inline_media_comment video_comment" id="media_comment_mid_studio_1">v</a></p>',
  )
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")

  pub_course = root.courses.create!(name: "Public Auth Course", workflow_state: "available", is_public_to_auth_users: true)
  pub_course.enroll_teacher(teacher, enrollment_state: "active")
end

att = nil
pub_att = nil
mo = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 1, 0)) do
  att = Attachment.create!(
    context: course, filename: "studio.mp4", display_name: "studio.mp4",
    content_type: "video/mp4", media_entry_id: "mid_studio_1",
    uploaded_data: Rack::Test::UploadedFile.new(Tempfile.new(["s", ".mp4"]).tap { |f| f.write("mp4bytes"); f.flush }.path, "video/mp4")
  )
  mo = MediaObject.create!(
    attachment: att, media_id: "mid_studio_1", title: "studio.mp4", media_type: "video",
    context: course, root_account: root
  )
  mo.media_tracks.create!(kind: "subtitles", locale: "en", content: "1\n00:00:00,000 --> 00:00:05,000\nHello")
  mo.media_tracks.create!(kind: "subtitles", locale: "fr", content: "1\n00:00:00,000 --> 00:00:05,000\nBonjour")

  pub_att = Attachment.create!(
    context: pub_course, filename: "pub.txt", display_name: "pub.txt",
    content_type: "text/plain",
    uploaded_data: Rack::Test::UploadedFile.new(Tempfile.new(["p", ".txt"]).tap { |f| f.write("pub"); f.flush }.path, "text/plain")
  )
end

# 1. Pages for process_incoming_html_content & api_user_content
media_page = nil
rich_page = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 2, 0)) do
  media_page = course.wiki_pages.create!(title: "CanvasStudioPlayer-test", body: "<p>empty</p>")
  rich_body = [
    '<p><select name="q1"><option value="1">A</option><option value="2">B</option></select></p>',
    '<p><a href="/media_objects/mid_studio_1" class="instructure_inline_media_comment video_comment" id="media_comment_mid_studio_1"><span>vid</span></a></p>',
    "<p><a href=\"http://other.example.com/courses/#{course.id}/files/#{att.id}/download?a=1&amp;a=2&amp;wrap#frag\">f1</a></p>",
    "<p><a href=\"/courses/#{pub_course.id}/files/#{pub_att.id}/download?verifier=old\">f2</a></p>",
  ].join
  rich_page = course.wiki_pages.build(title: "Rich Page", body: rich_body)
  rich_page.saving_user = teacher
  rich_page.save!
end

# 2. MultipleDropdowns quiz (cp20 `api_user_content HTML rewrite` hit)
quiz = nil
qq = nil
qs = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 3, 0)) do
  quiz = course.quizzes.create!(
    title: "Dropdown Quiz",
    description: '<p><img class="equation_image" alt="x+1" src="/equation_images/x"><span class="hidden-readable">stale</span></p><p><a href="/media_objects/mid_studio_1" class="instructure_inline_media_comment video_comment" id="media_comment_mid_studio_1">v</a></p>'
  )
  quiz.publish!
  qdata = {
    "position" => 1,
    "correct_comments" => "",
    "name" => "Q1",
    "question_type" => "multiple_dropdowns_question",
    "neutral_comments" => "",
    "incorrect_comments" => "",
    "question_name" => "Q1",
    "points_possible" => 1.0,
    "original_question_text" => "Choose [b1] and [b2]",
    "question_text" => "Choose [b1] and [b2]",
    "answers" => [
      { "comments" => "", "weight" => 100, "text" => "yes", "id" => 4390, "blank_id" => "b1" },
      { "comments" => "", "weight" => 0, "text" => "no", "id" => 1522, "blank_id" => "b1" },
      { "comments" => "", "weight" => 100, "text" => "ok", "id" => 3353, "blank_id" => "b2" },
      { "comments" => "", "weight" => 0, "text" => "bad", "id" => 599, "blank_id" => "b2" },
    ]
  }.with_indifferent_access
  qq = quiz.quiz_questions.create!(question_data: qdata)
  quiz.generate_quiz_data
  quiz.save!
  qs = quiz.generate_submission(s1)
end

# 3. Discussion topic + entry for view with brand overrides + assignment for rewrite_html
topic = nil
html_asg = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 4, 0)) do
  topic = course.discussion_topics.create!(title: "View Topic", message: "<p>top</p>", user: teacher, workflow_state: "active")
  topic.discussion_entries.create!(message: "<table><tr><td>cell</td></tr></table>", user: s1)
  html_asg = course.assignments.create!(
    title: "Equation Asg",
    description: '<p><img class="equation_image" alt="x+1" src="/equation_images/x"><span class="hidden-readable">stale</span></p><p><a href="/media_objects/mid_studio_1" class="instructure_inline_media_comment video_comment" id="media_comment_mid_studio_1">v</a></p>',
    workflow_state: "published",
  )
end

# 4. Mentions fixtures
m_topic = nil
m_entry = nil
m_entry_plain = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 5, 0)) do
  m_topic = course.discussion_topics.create!(title: "Mentions Topic", message: "<p>discuss</p>", user: teacher, workflow_state: "active")
  m_topic.subscribe(s1)
  m_topic.subscribe(s2)
  rich_m = "<p>Hi <span class=\"mceNonEditable mention\" data-mention=\"#{s1.id}\">@Old Name</span>&nbsp;<span title=\"a&quot;b\">x</span> <a href=\"/courses/#{course.id}/files/#{att.id}/download\">dl</a></p>"
  m_entry = m_topic.discussion_entries.create!(message: rich_m, user: teacher)
  m_entry_plain = m_topic.discussion_entries.create!(message: "<p>plain</p>", user: teacher)
end

# 5. Group discussion & group pages fixtures
c_group = nil
c_group_topic = nil
c_group_topic_att = nil
c_group_topic_del = nil
c_group_page = nil
a_group = nil
a_group_topic = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 6, 0)) do
  gc = course.group_categories.create!(name: "GCs")
  c_group = course.groups.create!(name: "Course Group 1", group_category: gc)
  c_group.add_user(teacher)
  c_group.add_user(s1)
  c_group_topic = c_group.discussion_topics.create!(title: "CG Topic", message: "<p>cg</p>", user: teacher)
  c_group_topic_att = c_group.discussion_topics.create!(title: "CG Att Topic", message: "<p>att</p>", user: teacher, attachment: att)
  c_group_topic_del = c_group.discussion_topics.create!(title: "CG Del Topic", message: "<p>del</p>", user: teacher)
  c_group_topic_del.destroy
  c_group_page = c_group.wiki_pages.create!(title: "Group Page One", body: "<p>gp</p>")

  a_group = root.groups.create!(name: "Account Group 1")
  a_group.add_user(teacher)
  a_group.add_user(s1)
  a_group_topic = a_group.discussion_topics.create!(title: "AG Topic", message: "<p>ag</p>", user: teacher)
end

# 6. Subaccount with block_editor + scheduled_page_publication for pages fixtures
be_acct = nil
be_course = nil
be_page = nil
be_group = nil
be_group_page = nil
ep = nil
ep_entry_allow = nil
ep_entry_deny = nil
ep_comment = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 7, 0)) do
  be_acct = root.sub_accounts.create!(name: "Block Editor Acct")
  be_acct.enable_feature!(:block_content_editor)
  root.enable_feature!(:scheduled_page_publication)
  be_course = be_acct.courses.create!(name: "BE Course", workflow_state: "available")
  be_course.enable_feature!(:block_content_editor_eap)
  be_course.enroll_teacher(teacher, enrollment_state: "active")
  be_course.enroll_student(s1, enrollment_state: "active")
  be_page = be_course.wiki_pages.create!(title: "BE Front", body: "<p>front</p>")
  be_course.wiki.update!(front_page_url: be_page.url)
  be_course.wiki_pages.create!(title: "BE Other", body: "<p>other</p>")
  be_group = be_course.groups.create!(name: "BE Group")
  be_group.add_user(teacher)
  be_group.add_user(s1)
  be_group_page = be_group.wiki_pages.create!(title: "BE Group Page", body: "<p>bgp</p>")
  be_group.wiki.update!(front_page_url: be_group_page.url)

  ep = Eportfolio.create!(user: teacher, name: "Teacher Portfolio", public: true)
  cat = ep.eportfolio_categories.create!(name: "Cat One")
  ep_entry_allow = ep.eportfolio_entries.create!(eportfolio_category: cat, name: "Entry Allow", allow_comments: true, show_comments: true)
  ep_entry_deny = ep.eportfolio_entries.create!(eportfolio_category: cat, name: "Entry Deny", allow_comments: false)
  ep_comment = ep_entry_allow.page_comments.create!(user: s1, message: "hello")
end

puts({
  root: root.id, course: course.id, pub_course: pub_course.id,
  teacher: teacher.id, s1: s1.id, s2: s2.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
  att: att.id, pub_att: pub_att.id,
  media_page: media_page.url, rich_page: rich_page.url,
  quiz: quiz.id, qq: qq.id, qs: qs.id, qs_token: qs.validation_token, qs_attempt: qs.attempt,
  topic: topic.id, html_asg: html_asg.id,
  m_topic: m_topic.id, m_entry: m_entry.id, m_entry_plain: m_entry_plain.id,
  c_group: c_group.id, c_group_topic: c_group_topic.id, c_group_topic_att: c_group_topic_att.id,
  c_group_topic_del: c_group_topic_del.id, c_group_page: c_group_page.url,
  a_group: a_group.id, a_group_topic: a_group_topic.id,
  be_course: be_course.id, be_page: be_page.url, be_group: be_group.id, be_group_page: be_group_page.url,
  ep: ep.id, ep_entry_allow: ep_entry_allow.id, ep_entry_deny: ep_entry_deny.id, ep_comment: ep_comment.id,
}.to_json)
