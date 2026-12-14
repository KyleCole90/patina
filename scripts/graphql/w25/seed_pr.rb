# frozen_string_literal: true

# Wave 25: peer reviews of submissions with files and media (GetPeerReviewAssignment).
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
student = User.find(seed.fetch("student_id"))
reviewer = User.create!(name: "W25 Reviewer", short_name: "Reviewer")
reviewer_p = reviewer.pseudonyms.create!(unique_id: "w25_pr_#{Time.now.to_i}_#{rand(99_999)}", account: course.root_account)
course.enroll_student(reviewer, enrollment_state: "active")

files = course.assignments.create!(title: "PR files", points_possible: 5, submission_types: "online_upload",
                                   workflow_state: "published", peer_reviews: true)
pdf = student.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4 w25"), filename: "essay.pdf",
                                  display_name: "essay.pdf", content_type: "application/pdf")
png = student.attachments.create!(uploaded_data: StringIO.new("png"), filename: "pic.png", display_name: "pic.png",
                                  content_type: "image/png")
sub = files.submit_homework(student, submission_type: "online_upload", attachments: [pdf, png])
own = reviewer.attachments.create!(uploaded_data: StringIO.new("mine"), filename: "mine.txt", content_type: "text/plain")
files.submit_homework(reviewer, submission_type: "online_upload", attachments: [own])
files.assign_peer_review(reviewer, student)

media = course.assignments.create!(title: "PR media", points_possible: 5, submission_types: "media_recording",
                                   workflow_state: "published", peer_reviews: true)
MediaObject.create!(media_id: "0_w25pr", media_type: "video", title: "Clip", context: student, user: student)
media.submit_homework(student, submission_type: "media_recording", media_comment_id: "0_w25pr", media_comment_type: "video")
media.submit_homework(reviewer, submission_type: "media_recording", media_comment_id: "0_w25pr", media_comment_type: "video")
media.assign_peer_review(reviewer, student)

seed["reviewer_pid"] = reviewer_p.id
seed["pr_files"] = files.id
seed["pr_files_sub"] = sub.id
seed["pr_pdf"] = pdf.id
seed["pr_png"] = png.id
seed["pr_media"] = media.id
File.write(ARGV.fetch(0), JSON.generate(seed))
