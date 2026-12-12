# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Search", workflow_state: "available", account: root)
course.enable_feature!(:smart_search)
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Search #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
a = course.assignments.create!(title: "Project", description: "<p>Details &amp; dates</p>", workflow_state: "published",
                               due_at: Time.utc(2026, 5, 15))
b = course.assignments.create!(title: "Future", workflow_state: "unpublished")
d = course.discussion_topics.create!(title: "Introductions", message: "<b>Share</b>", user: users[:t],
                                    workflow_state: "active")
w = course.wiki_pages.create!(title: "Overview", body: "The <b>plan</b>", workflow_state: "active")
[a, b, d, w].each_with_index do |item, i|
  item.embeddings.create!(embedding: [1.0, (i + 1) / 4.0, 0.1].to_json, version: 2)
end
course.update!(search_embedding_version: 2)
incomplete = Course.create!(name: "Incomplete", workflow_state: "available", account: root)
incomplete.enable_feature!(:smart_search)
incomplete.enroll_teacher(users[:t], enrollment_state: "active")
incomplete.assignments.create!(title: "Unindexed")
out[:incomplete] = incomplete.id
puts out.to_json
