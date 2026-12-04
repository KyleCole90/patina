# frozen_string_literal: true
# Gate 1 fixtures for GetModuleItemsQuery: a module whose items' content
# rows were deleted outright, and one with every content kind intact.
require "json"
tag = "w17mod_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |name|
  u = User.create!(name: "#{tag} #{name}")
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{name}@example.com", account: Account.default)
  [u, p]
end
teacher, tp = mk.call("teacher")
student, sp = mk.call("student")
_, op = mk.call("outsider")
course = Course.create!(name: tag, account: Account.default, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
build = lambda do |m|
  a = course.assignments.create!(title: "#{tag} a", points_possible: 5)
  wp = course.wiki_pages.create!(title: "#{tag} p", body: "x")
  d = course.discussion_topics.create!(title: "#{tag} d", message: "x")
  q = course.quizzes.create!(title: "#{tag} q")
  f = Attachment.create!(context: course, uploaded_data: StringIO.new("hello"), filename: "#{tag}.txt")
  [a, wp, d, q, f].each { |c| m.add_item(type: c.class.name.demodulize.underscore, id: c.id) }
  m.add_item(type: "context_module_sub_header", title: "#{tag} header")
  [a, wp, d, q, f]
end
intact = course.context_modules.create!(name: "#{tag} intact")
build.call(intact)
gone = course.context_modules.create!(name: "#{tag} gone")
rows = build.call(gone)
ActiveRecord::Base.transaction do
  ActiveRecord::Base.connection.execute("SET LOCAL session_replication_role = replica")
  rows.each { |r| r.class.where(id: r.id).delete_all }
end
puts JSON.generate("intact" => intact.id, "gone" => gone.id, "teacher_pid" => tp.id, "student_pid" => sp.id, "outsider_pid" => op.id)
