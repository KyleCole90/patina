# frozen_string_literal: true
# Fixture for blueprint file/folder restrictions parity (wave 13).
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("BP Teacher")
student, student_p = mk("BP Student")
master = Course.create!(name: "BP Master", account:)
child = Course.create!(name: "BP Child", account:)
[master, child].each { |c| c.offer!; c.enroll_teacher(teacher, enrollment_state: "active") }
child.enroll_student(student, enrollment_state: "active")
template = MasterCourses::MasterTemplate.set_as_master_course(master)
template.add_child_course!(child)
mroot = Folder.root_folders(master).first
mk_file = ->(ctx, name, folder, **o) { Attachment.create!(context: ctx, filename: name, display_name: name, content_type: "application/pdf", uploaded_data: StringIO.new("%PDF"), folder:, **o) }
m_locked = mk_file.call(master, "m_locked.pdf", mroot)
m_open = mk_file.call(master, "m_open.pdf", mroot)
m_plain = mk_file.call(master, "m_plain.pdf", mroot)
template.content_tag_for(m_locked).update!(restrictions: { content: true })
template.content_tag_for(m_open).update!(restrictions: {})
croot = Folder.root_folders(child).first
sub = croot.sub_folders.create!(name: "locked dir", context: child)
deep = sub.sub_folders.create!(name: "deep", context: child)
free = croot.sub_folders.create!(name: "free dir", context: child)
mid_locked = template.migration_id_for(m_locked)
mid_open = template.migration_id_for(m_open)
c_locked = mk_file.call(child, "c_locked.pdf", deep, migration_id: mid_locked)
c_open = mk_file.call(child, "c_open.pdf", croot, migration_id: mid_open)
c_own = mk_file.call(child, "c_own.pdf", croot)
reqs = [
  ["master root files", "GET", "/api/v1/folders/#{mroot.id}/files", "teacher"],
  ["master file", "GET", "/api/v1/files/#{m_locked.id}", "teacher"],
  ["master file status include", "GET", "/api/v1/files/#{m_locked.id}?include[]=blueprint_course_status", "teacher"],
  ["master plain file", "GET", "/api/v1/courses/#{master.id}/files/#{m_plain.id}?include[]=blueprint_course_status", "teacher"],
  ["child root files", "GET", "/api/v1/folders/#{croot.id}/files", "teacher"],
  ["child deep files", "GET", "/api/v1/folders/#{deep.id}/files", "teacher"],
  ["child file", "GET", "/api/v1/files/#{c_locked.id}?include[]=blueprint_course_status", "teacher"],
  ["child root folders", "GET", "/api/v1/folders/#{croot.id}/folders", "teacher"],
  ["child sub folders", "GET", "/api/v1/folders/#{sub.id}/folders", "teacher"],
  ["child root files student", "GET", "/api/v1/folders/#{croot.id}/files", "student"],
  ["child root folders student", "GET", "/api/v1/folders/#{croot.id}/folders", "student"],
  ["child course files", "GET", "/api/v1/courses/#{child.id}/files", "teacher"],
]
puts({ teacher_p: teacher_p.id, student_p: student_p.id, reqs: }.to_json)
