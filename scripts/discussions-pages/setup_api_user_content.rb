# frozen_string_literal: true
# Seeds wiki pages with rich HTML / file links / media / iframes for
# api_user_content Gate 1 parity checks (slot 10).

require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

course = Course.create!(name: "UC", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
outsider, o_ps = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

f_course = course.attachments.create!(uploaded_data: StringIO.new("abc"), filename: "video1.mp4", content_type: "video/mp4")
f_user = teacher.attachments.create!(uploaded_data: StringIO.new("txt"), filename: "a_file.txt", content_type: "text/plain")
f_img = course.attachments.create!(uploaded_data: StringIO.new("png"), filename: "email.png", content_type: "image/png")

pages = {}
Timecop.freeze(now) do
  pages[:file_links] = course.wiki_pages.create!(
    title: "FileLinks",
    body: "<a id='link1' class='instructure_file_link instructure_scribd_file'\n  href='/users/#{teacher.id}/files/#{f_user.id}?wrap=1&verifier=#{f_user.uuid}'>file link</a>\n<a id='page' class='instructure_file_link' href='/courses/#{course.id}/pages/other-page'>internal</a>\n<a id='ext' href='http://instructure.com'>ext</a>",
    saving_user: teacher
  ).url
  pages[:video_link] = course.wiki_pages.create!(
    title: "VideoLink",
    body: "<a id=\"media_comment_0_deadbeef\" class=\"instructure_file_link instructure_video_link\" title=\"Video.mp4\"\n  href=\"/courses/#{course.id}/files/#{f_course.id}/download?wrap=1\">Video</a>",
    saving_user: teacher
  ).url
  pages[:img_file] = course.wiki_pages.create!(
    title: "ImgFile",
    body: "<p><img src=\"/courses/#{course.id}/files/#{f_img.id}\"></p>",
    saving_user: teacher
  ).url
  pages[:csp_iframe] = course.wiki_pages.create!(
    title: "CspIframe",
    body: "<iframe\n width=\"560\"\n height=\"315\"\n src=\"https://www.youtube.com/embed/dQw4w9WgXcQ\"\n frameborder=\"0\"\n allowfullscreen></iframe>",
    saving_user: teacher
  ).url
  pages[:yt_malformed] = course.wiki_pages.create!(
    title: "YtMalformed",
    body: "<iframe src=\"https://www.youtube.com/embed/example_video_id\"</iframe>",
    saving_user: teacher
  ).url
  pages[:table_link] = course.wiki_pages.create!(
    title: "TableLink",
    body: "<p><table style=\"width: 100%;\" border=\"1\"><tbody><tr><td>cell 1</td></tr></tbody></table></p><p><a class=\"instructure_file_link\" href=\"/files/#{f_course.id}/download\" target=\"_blank\">a.html</a></p>",
    saving_user: teacher
  ).url
end

puts JSON.generate(
  now: now.iso8601,
  course_id: course.id,
  pages: pages,
  teacher: t_ps,
  student: s_ps,
  outsider: o_ps
)
