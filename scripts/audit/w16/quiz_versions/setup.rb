# frozen_string_literal: true
# Twin courses: every quiz write the check suite sends (API, classic web,
# date details, module item title, questions) on Quizzes::Quiz, whose
# simply_versioned yaml is every column plus attachment_associations.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "QV Teacher")
teacher.pseudonyms.create!(unique_id: "qv_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "QV", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  mk = ->(title) { course.quizzes.create!(title:, quiz_type: "assignment") }
  q_upd = mk.call("upd")
  q_pub = mk.call("pub")
  q_del = mk.call("del")
  q_web = mk.call("web")
  q_lod = mk.call("lod")
  q_mod = mk.call("mod")
  q_qst = mk.call("qst")
  q_cdel = mk.call("cdel")
  file = Attachment.create!(context: course, filename: "f.txt", uploaded_data: StringIO.new("x"), user: teacher)
  mod = course.context_modules.create!(name: "M")
  tag_mod = mod.add_item(type: "quiz", id: q_mod.id)
  out[side] = { course: course.id, q_upd: q_upd.id, q_pub: q_pub.id, q_del: q_del.id, q_web: q_web.id,
                q_lod: q_lod.id, q_mod: q_mod.id, q_qst: q_qst.id, q_cdel: q_cdel.id, mod: mod.id,
                tag_mod: tag_mod.id, file: file.id, teacher: teacher.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
