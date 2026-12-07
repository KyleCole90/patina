# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the html-b gate 1: stored HTML the
# user-content rewrite now serves (MathML, SVG, template, raw-text elements,
# course links with a trailing slash, plain text Nokogiri escapes), a quiz a
# student is taking, and a topic for mentions. Stored HTML is written with
# update_columns, as legacy rows hold it unsanitized. Prints one JSON line.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end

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
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
c = course.id

att = Attachment.create!(context: course, filename: "f.txt", display_name: "f.txt",
                         uploaded_data: Rack::Test::UploadedFile.new(Tempfile.new(["f", ".txt"]).tap { |f| f.write("hello"); f.flush }.path, "text/plain"))

bodies = {
  "math" => "<p>x</p><math><mi>x</mi><mo>&gt;</mo><mfrac><mn>1</mn><mn>2</mn></mfrac></math>",
  "svg" => "<svg viewBox=\"0 0 1 1\"><a xlink:href=\"/courses/#{c}/files/#{att.id}/download\"><text>t</text></a><foreignObject><p>q</p></foreignObject></svg>",
  "template" => "<template><b>t</b><td>c</td></template><p>a</p>",
  "raw" => "<style>p>q</style><script>a<b</script><noscript><p>n &amp; m</p></noscript><iframe src=\"/x\"><p>f</p></iframe>",
  "home" => "<a href=\"/courses/#{c}/\">home</a> /courses/#{c}/pages/ <img src=\"/images/x.png\"><a href=\"/courses/#{c}/files/#{att.id}/download\">f</a>",
  "plain" => "a > b   c\r\nd",
  "marks" => "<p>$CANVAS_COURSE_REFERENCE$/files/1 $WIKI_REFERENCE$/pages/x user_content <span data-mathml=\"m\">m</span></p>",
}

topics = {}
pages = {}
asgs = {}
bodies.each do |k, html|
  t = course.discussion_topics.create!(title: "T #{k}", message: "<p>x</p>", user: teacher, workflow_state: "active")
  t.update_columns(message: html)
  topics[k] = t.id
  pg = course.wiki_pages.create!(title: "P #{k}", body: "<p>x</p>", user: teacher)
  pg.update_columns(body: html)
  pages[k] = pg.url
  a = course.assignments.create!(title: "A #{k}", workflow_state: "published")
  a.update_columns(description: html)
  asgs[k] = a.id
end

quizzes = {}
bodies.each do |k, html|
  q = course.quizzes.create!(title: "Q #{k}", description: "<p>x</p>")
  q.quiz_questions.create!(question_data: { question_type: "multiple_choice_question", question_name: "Q1", points_possible: 1,
                                            question_text: "<p>pick</p>",
                                            answers: [{ id: 11, text: "yes", html: "<b>yes</b>", weight: 100 }, { id: 12, text: "no", weight: 0 }] })
  q.generate_quiz_data
  q.workflow_state = "available"
  q.published_at = Time.utc(2026, 5, 1)
  q.save!
  q.update_columns(description: html)
  quizzes[k] = q.id
end
# a quiz s1 is taking, its question and answer HTML from the bodies
take = course.quizzes.create!(title: "Take", description: "<p>x</p>")
tq = take.quiz_questions.create!(question_data: { question_type: "multiple_choice_question", question_name: "Q1", points_possible: 1, question_text: "q" })
tq.update_columns(question_data: { question_type: "multiple_choice_question", question_name: "Q1", points_possible: 1,
                                   question_text: bodies["math"] + bodies["home"],
                                   answers: [{ id: 11, text: "yes", html: bodies["svg"], weight: 100 }, { id: 12, text: "no", html: bodies["plain"], weight: 0 }] })
tq.reload
take.generate_quiz_data
take.workflow_state = "available"
take.published_at = Time.utc(2026, 5, 1)
take.save!
take.update_columns(description: bodies["raw"] + bodies["template"])
sub = take.generate_submission(s1)

event = course.calendar_events.create!(title: "E", start_at: Time.utc(2026, 5, 10, 10), end_at: Time.utc(2026, 5, 10, 11))
event.update_columns(description: bodies["plain"])

mention_topic = course.discussion_topics.create!(title: "Mentions", message: "<p>m</p>", user: teacher, workflow_state: "active")

puts JSON.generate(
  root: root.id, course: c, att: att.id, topics:, pages:, asgs:, quizzes:, take: take.id, take_sub: sub.id,
  event: event.id, mention_topic: mention_topic.id, teacher_id: teacher.id, s1_id: s1.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id
)
