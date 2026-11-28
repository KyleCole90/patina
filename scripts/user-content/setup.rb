# frozen_string_literal: true

# Fixtures for the user-content gate 1 diff: assignments whose descriptions
# exercise api_user_content's file and link rewriting.
require "json"

Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
precise = ENV["PRECISE"] == "1"
precise ? Account.site_admin.enable_feature!(:precise_link_replacements) : Account.site_admin.disable_feature!(:precise_link_replacements)

ts = Time.now.to_i
mk = lambda do |name|
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "uc-#{name.downcase}-#{ts}@example.com", account: root)
  [u, p]
end
teacher, teacher_p = mk.call("Teacher")
student, student_p = mk.call("Student")
outsider, outsider_p = mk.call("Outsider")
course = root.courses.create!(name: "UC Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

def att(ctx, name, ct = "image/png")
  Attachment.create!(context: ctx, filename: name, display_name: name, content_type: ct, uploaded_data: StringIO.new("data #{name}"))
end
a1 = att(course, "one.png")
locked = att(course, "locked.png")
locked.update!(locked: true)
video = att(course, "clip.mp4", "video/mp4")
video.update!(locked: true)
gone = att(course, "gone.png")
gone.destroy
old = att(course, "replaced.png")
old.destroy
new_att = att(course, "replaced.png")
group = course.groups.create!(name: "g")
group.add_user(teacher)
ga = att(group, "g.png")
mine = att(teacher, "mine.png")
other_course = root.courses.create!(name: "Other")
oa = att(other_course, "o.png")

c = "/courses/#{course.id}"
descs = {
  "download" => %(<img src="#{c}/files/#{a1.id}/download" alt="important">),
  "preview" => %(<img src="#{c}/files/#{a1.id}/preview" alt="x">),
  "absolute" => %(<img src="http://www.example.com#{c}/files/#{a1.id}/download" alt="x">),
  "wrap" => %(<img src="#{c}/files/#{a1.id}/download?wrap=1" alt="x">),
  "replaced" => %(<img src="#{c}/files/#{old.id}/download" alt="x">),
  "deleted" => %(<p><a href="#{c}/files/#{gone.id}/download">gone</a></p>),
  "locked" => %(<img src="#{c}/files/#{locked.id}/preview" alt="x">),
  "locked_video" => %(<a href="#{c}/files/#{video.id}/download">v</a>),
  "group" => %(<img src="/groups/#{group.id}/files/#{ga.id}/download">),
  "user_file" => %(<a href="/users/#{teacher.id}/files/#{mine.id}/download?verifier=abc">m</a>),
  "contextless" => %(<a class="instructure_file_link" href="/files/#{a1.id}/download">f</a>),
  "other_course" => %(<a href="/courses/#{other_course.id}/files/#{oa.id}/download">o</a>),
  "text_url" => %(<p>see #{c}/files/#{a1.id}/download?a=1&amp;b=2 here</p>),
  "link_text" => %(<a href="#{c}/files/#{a1.id}">#{c}/files/#{a1.id}</a>),
  "video_mc" => %(<a href="/media_objects/qwerty" class="instructure_inline_media_comment video_comment" id="media_comment_qwerty">Watch</a>),
  "audio_mc" => %(<a href="/media_objects/abcde" class="instructure_inline_media_comment audio_comment" id="media_comment_abcde">Listen</a>),
  "hostname" => "<p>\n  Hello, students.<br>\n  <img src='/equation_images/1234'>\n  <a href='/help'>click for teh help</a>\n  <a href='//example.com/quiz'>a quiz</a>\n  <a href='http://example.com/test1'>moar</a>\n  <a href='invalid url'>broke</a>\n</p>\n",
  "object" => '<object width="100%" /><embed src="/courses/1/files/2/download"><object data="/files/3">x</object>',
  "object_sizes" => '<p><object width="100" height="50px"><param key="width" value="9"></object><embed style="width: 20%; height:7" src="/x.swf"><object class="k" style="border:0">y</object></p>',
  "mailto" => '<a href="mailto:djmankiewicz@homestarrunner,com">e-nail</a>',
  "api_links" => %(<a href="#{c}/assignments">a</a><a href="#{c}/pages/foo">p</a><a href="#{c}/quizzes/5">q</a><a href="#{c}/modules">m</a><a href="#{c}/discussion_topics">d</a>),
}
ids = descs.to_h do |k, d|
  [k, course.assignments.create!(title: k, description: d, workflow_state: "published", saving_user: teacher).id]
end

course.saving_user = teacher
course.update!(syllabus_body: descs["download"] + descs["video_mc"])
sub_asg = course.assignments.create!(title: "sub", submission_types: "online_text_entry", workflow_state: "published")
sub = sub_asg.submit_homework(student, submission_type: "online_text_entry", body: descs["download"] + descs["locked"])
sub_asg.update!(description: descs["download"], saving_user: teacher)

topic = course.discussion_topics.create!(title: "t", message: descs["download"] + descs["locked"], user: teacher, saving_user: teacher, workflow_state: "active")
entry = topic.discussion_entries.create!(message: descs["wrap"], user: teacher, saving_user: teacher)
reply = topic.discussion_entries.create!(message: descs["group"] + descs["contextless"], user: student, parent_entry: entry, saving_user: student)
gtopic = group.discussion_topics.create!(title: "g", message: descs["group"], user: teacher, saving_user: teacher)
page = course.wiki_pages.create!(title: "UC Page", body: descs["download"] + %(<iframe src="/media_attachments_iframe/#{video.id}?type=video"></iframe>), saving_user: teacher)

links = %w[assignments assignments/9~123 wiki wiki/test-wiki-page wiki/test-wiki-page-2?titleize=0 pages pages/test-wiki-page
           pages/test-wiki%20page-2?titleize=0 discussion_topics discussion_topics/456 files files/789/download?verifier=lolcats
           quizzes quizzes/999 modules modules/1024].map { |l| %(<a href='#{c}/#{l}'>x</a>) }
links << %(<a href='/files/789/download?verifier=lolcats'>f</a>)
links << %(<a href='#{c}/external_tools/retrieve?url=http://lti-tool-provider.example.com/lti_tool'>LTI</a>)
ep = course.wiki_pages.create!(title: "endpoints", body: "<p>#{links.join("\n")}</p>", saving_user: teacher)

puts JSON.generate(
  endpoints_url: ep.url,
  course_id: course.id,
  group_id: group.id,
  topic_id: topic.id,
  entry_id: entry.id,
  gtopic_id: gtopic.id,
  page_url: page.url,
  sub_asg_id: sub_asg.id,
  student_id: student.id,
  assignments: ids,
  users: { teacher: teacher_p.id, student: student_p.id, outsider: outsider_p.id }
)
