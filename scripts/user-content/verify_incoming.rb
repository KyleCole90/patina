# frozen_string_literal: true

# After http_diff_incoming.py: each title was created once by Rails and once
# by Rust. Prints the titles whose two records got different
# attachment_associations (attachment, user, concern, root account).
require "json"

course = Course.find(ENV.fetch("COURSE_ID"))
rows = lambda do |rec|
  AttachmentAssociation.where(context: rec).order(:attachment_id)
                       .pluck(:attachment_id, :user_id, :context_concern, :root_account_id)
end
bad = []
checked = 0
notes = AccountNotification.where(account: course.root_account).where("created_at > ?", 1.hour.ago)
[course.discussion_topics, course.wiki_pages, course.calendar_events, course.assignments, notes].each do |scope|
  scope.group_by { |r| (r.try(:title) || r.subject).sub(/ page\z/, "") }.each do |title, recs|
    next unless recs.size == 2

    checked += 1
    a, b = recs.map { |r| rows.call(r) }
    bad << [scope.klass.name, title, a, b] unless a == b
  end
end
puts JSON.generate(checked:, mismatched: bad)
