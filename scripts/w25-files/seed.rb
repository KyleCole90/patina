# frozen_string_literal: true

require "json"
require "stringio"

raise "gate requires slot 7" unless ActiveRecord::Base.connection.current_database == "canvas_test_7"
PluginSetting.where(name: "kaltura").delete_all
root = Account.default
root.update!(allowed_services: "+avatars")
make_user = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "w24g#{u.id}@example.com",
                           password: "pass12345", password_confirmation: "pass12345")
  [u, p]
end
admin, ap = make_user.call("Admin")
root.account_users.create!(user: admin)
teacher, tp = make_user.call("Teacher")
student, sp = make_user.call("Student")
other, op = make_user.call("Outsider")
owner, owp = make_user.call("Owner Person")
owner.update!(short_name: "Owny", time_zone: "America/Denver")
course = Course.create!(name: "Files2", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(owner, enrollment_state: "active")
froot = Folder.root_folders(course).first
mk = lambda do |ctx, name, ct = "text/plain", folder = nil, data = "data #{name}"|
  ctx.attachments.create!(uploaded_data: StringIO.new(data), filename: name, display_name: name,
                          folder: folder || Folder.root_folders(ctx).first, content_type: ct)
end
file = mk.call(course, "a.pdf", "application/pdf")
swf = mk.call(course, "movie.swf", "application/x-shockwave-flash")
swf2 = mk.call(course, "movie.bin", "application/x-shockwave-flash")
owner_file = mk.call(owner, "owned.pdf", "application/pdf")
owner_txt = mk.call(owner, "owned.txt", "text/plain")
# study assist on a second course
scourse = Course.create!(name: "Study", account: root, workflow_state: "available")
scourse.enroll_teacher(teacher, enrollment_state: "active")
scourse.enroll_student(student, enrollment_state: "active")
Account.site_admin.allow_feature!(:study_assist) rescue nil
root.allow_feature!(:study_assist) rescue nil
scourse.enable_feature!(:study_assist)
scourse.disable_feature!(:study_assist_quiz_me)
sfile = mk.call(scourse, "s.pdf", "application/pdf")
# merged user
mfrom, = make_user.call("Merged away")
mto, mtop = make_user.call("Merged into")
mfile = mk.call(mfrom, "m.pdf", "application/pdf")
UserMerge.from(mfrom).into(mto)
# groups for files#index
group = course.groups.create!(name: "Team")
group.add_user(student)
gcourse = Course.create!(name: "Stale", account: root, workflow_state: "available")
genr = gcourse.enroll_student(student, enrollment_state: "active")
sgroup = gcourse.groups.create!(name: "Stale team")
sgroup.add_user(student)
genr.enrollment_state.update_columns(state_is_current: false)
agroup = root.groups.create!(name: "Account team")
agroup.add_user(student)
# module-gated course file
mcourse = Course.create!(name: "Modules", account: root, workflow_state: "available", is_public: true)
mcourse.enroll_teacher(teacher, enrollment_state: "active")
mcourse.enroll_student(student, enrollment_state: "active")
m1 = mcourse.context_modules.create!(name: "First")
page = mcourse.wiki_pages.create!(title: "Read me", body: "x")
t1 = m1.add_item(type: "wiki_page", id: page.id)
m1.update!(completion_requirements: { t1.id => { type: "must_view" } })
m2 = mcourse.context_modules.create!(name: "Second", prerequisites: [{ id: m1.id, type: "context_module", name: "First" }])
gated = mk.call(mcourse, "gated.txt")
m2.add_item(type: "attachment", id: gated.id)
# assessment question files
bank = course.assessment_question_banks.create!(title: "Bank")
aq = bank.assessment_questions.create!(question_data: { question_type: "essay_question", question_text: "q" })
aqf = aq.attachments.create!(uploaded_data: StringIO.new("aqdata"), filename: "aq.txt", display_name: "aq.txt", content_type: "text/plain")
# icon maker icons with odd metadata
icons = {}
{ "ok" => '{"type":"x"}', "arr" => "[1,2]", "str" => '"s"', "num" => "5", "flt" => "1.5", "nul" => "null",
  "tru" => "true", "bad" => "{bad", "blank" => "  " }.each do |k, meta|
  icons["icon_#{k}"] = mk.call(course, "icon_#{k}.svg", "image/svg+xml", nil,
                               "<svg><metadata>#{meta}</metadata></svg>").tap { |a| a.update_columns(category: "icon_maker_icons") }.id
end
# differentiated file
diff = mk.call(course, "diff.txt")
diff.update_columns(only_visible_to_overrides: true)
# folders with sub folders for reorder
oroot = Folder.root_folders(owner).first
oroot.sub_folders.create!(name: "osub", context: owner)
aroot = Folder.root_folders(root).first
aroot.sub_folders.create!(name: "asub", context: root)
# avatars
teacher.update!(avatar_image_url: "http://localhost/images/thumbnails/#{file.id}/#{file.uuid}", avatar_image_source: "attachment",
                avatar_state: "approved")
# wave 25: no-context files#show
gone = mk.call(owner, "gone.txt")
gone.update_columns(user_id: owner.id)
gone.destroy
gone_img = mk.call(owner, "gone.png", "image/png")
gone_img.update_columns(user_id: owner.id)
gone_img.destroy
gone_c = mk.call(course, "gonec.pdf", "application/pdf")
gone_c.destroy
lockedf = mk.call(course, "locked.pdf", "application/pdf")
lockedf.update!(locked: true)
cimg = mk.call(course, "pic.png", "image/png")
chtml = mk.call(course, "page.html", "text/html")
w25 = { gone: gone.id, gone_img: gone_img.id, gone_c: gone_c.id, lockedf: lockedf.id, lockedf_uuid: lockedf.uuid,
        cimg: cimg.id, cimg_uuid: cimg.uuid, chtml: chtml.id, chtml_uuid: chtml.uuid, file_uuid: file.uuid, swf_uuid: swf.uuid }
puts({ **w25, root: root.id, course: course.id, scourse: scourse.id, mcourse: mcourse.id, admin_p: ap.id, teacher_p: tp.id,
       student_p: sp.id, other_p: op.id, owner_p: owp.id, mto_p: mtop.id, owner: owner.id, mfrom: mfrom.id, mto: mto.id,
       teacher: teacher.id, student: student.id, file: file.id, swf: swf.id, swf2: swf2.id, owner_file: owner_file.id, owner_file_uuid: owner_file.uuid, owner_txt_uuid: owner_txt.uuid, mfile_uuid: mfile.uuid,
       owner_txt: owner_txt.id, sfile: sfile.id, mfile: mfile.id, group: group.id, sgroup: sgroup.id, agroup: agroup.id,
       gcourse: gcourse.id, gated: gated.id, oroot: oroot.id, aroot: aroot.id, diff: diff.id, **icons, aq: aq.id, aqf: aqf.id, froot: froot.id }.to_json)
