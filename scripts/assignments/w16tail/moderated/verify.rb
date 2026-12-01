# frozen_string_literal: true

# Compares the two twins' rows after the steps: assignments, quizzes, topics,
# their versions, stream items, smart alerts, submissions, module progressions.
require "json"
setup = JSON.parse(ENV.fetch("FIXTURES"))

def state(e)
  since = Time.zone.parse(e["since"])
  course = Course.find(e["course_id"])
  asgs = AbstractAssignment.where(context: course).order(:title, :sub_assignment_tag).to_a
  quizzes = Quizzes::Quiz.where(context: course).order(:title).to_a
  topics = course.discussion_topics.order(:title).to_a
  names = {}
  e.each { |k, v| names[v] = k if v.is_a?(Integer) }
  asgs.each { |a| names[a.id] = "a_#{a.title}_#{a.sub_assignment_tag}" }
  quizzes.each { |q| names[q.id] = "q_#{q.title}" }
  topics.each { |t| names[t.id] = "t_#{t.title}" }
  pages = course.wiki_pages.order(:title).to_a
  pages.each { |pg| names[pg.id] = "p_#{pg.title}" }
  ovs = AssignmentOverride.where(assignment_id: asgs.map(&:id)).order(:assignment_id, :set_type, :id).to_a
  ovnames = ovs.each_with_index.to_h { |o, i| [o.id, "ov#{i}"] }
  norm = lambda do |str|
    str.to_s.gsub(/^(\s*)(lti_context_id|anonymous_id|lti_id|uuid|lti_resource_link_id): \S+$/, "\\1\\2: X")
       .gsub(/\b(teacher|teacher2|ta|student|MG) [ru]\b/, "\\1 X")
       .gsub(/(course|assignment|discussion_topic|user|quiz)_(\d+)/) { "#{$1}_#{names[$2.to_i] || "N"}" }
       .gsub(/#{Time.now.utc.strftime("%Y-%m-%d")} [\d:.]+ Z/, "NOW")
       .gsub(/\b\d+\b/) { |d| names[d.to_i] || (d.size > 2 ? "N" : d) }
  end
  ts = ->(t) { t&.utc&.iso8601 }
  recent = ->(t) { t && t >= since }
  skip = %w[id created_at updated_at lti_context_id context_id assignment_group_id root_account_id parent_assignment_id group_category_id
            assignment_id last_assignment_id quiz_data context_code user_id edited_at posted_at last_reply_at published_at]
  attrs = lambda do |r|
    r.attributes.except(*skip).transform_values { |x| x.is_a?(Time) ? ts.call(x) : x }.transform_values { |x| x.is_a?(String) ? norm.call(x) : x }.transform_values { |x| x.is_a?(Integer) && x > 999 ? (names[x] || "N") : x }
  end
  vers = lambda do |type, ids|
    Version.where(versionable_type: type, versionable_id: ids).order(:versionable_id, :number).map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml)] }
  end
  {
    asgs: asgs.map { |a| [names[a.id], attrs.call(a), recent.call(a.updated_at)] },
    quizzes: quizzes.map { |q| [names[q.id], attrs.call(q), recent.call(q.updated_at)] },
    topics: topics.map { |t| [names[t.id], attrs.call(t), recent.call(t.updated_at), recent.call(t.edited_at)] },
    pages: pages.map { |pg| [names[pg.id], attrs.call(pg).except("url", "current_lookup_id", "revised_at", "body"), recent.call(pg.updated_at)] },
    # parsed: Rust's page version YAML has no Psych anchors (w16-versions-audit "Left")
    page_versions: Version.where(versionable_type: "WikiPage", versionable_id: pages.map(&:id)).order(:versionable_id, :number)
                          .map { |v| [names[v.versionable_id], v.number, norm.call(YAML.unsafe_load(v.yaml).except("created_at", "updated_at", "revised_at").sort.to_h.inspect)] },
    ovs: ovs.map { |o| [ovnames[o.id], attrs.call(o).except("set_id"), recent.call(o.updated_at)] },
    override_versions: Version.where(versionable_type: "AssignmentOverride", versionable_id: ovs.map(&:id)).order(:versionable_id, :number)
                              .map { |v| [ovnames[v.versionable_id], v.number, norm.call(v.yaml).gsub(/^id: .*$/, "")] },
    post_policies: PostPolicy.where(course_id: course.id).order(:assignment_id).map { |pp| [names[pp.assignment_id], pp.post_manually] },
    scores: Score.joins(:enrollment).where(enrollments: { course_id: course.id }).order("enrollments.user_id", :assignment_group_id, :course_score)
                 .map { |sc| [names[sc.enrollment.user_id], sc.workflow_state, sc.course_score, sc.current_score, sc.final_score] },
    events: AnonymousOrModerationEvent.where(assignment_id: asgs.map(&:id)).order(:id)
                                      .map { |ev| [names[ev.assignment_id], names[ev.user_id], ev.event_type, ev.payload.sort.to_h.inspect.gsub(/\b\d{4,}\b/) { |d| names[d.to_i] || "N" }] },
    selections: ModeratedGrading::Selection.where(assignment_id: asgs.map(&:id)).order(:assignment_id, :student_id).map { |m| [names[m.assignment_id], names[m.student_id]] },
    versions: vers.call("Assignment", asgs.map(&:id)),
    quiz_versions: vers.call("Quizzes::Quiz", quizzes.map(&:id)),
    streams: StreamItem.where(asset_type: "DiscussionTopic", asset_id: topics.map(&:id)).order(:asset_id).map do |s|
      [names[s.asset_id], norm.call(s.read_attribute(:data).to_yaml).gsub(/^.*(created_at|updated_at|posted_at|edited_at|last_reply_at):.*$/, ""),
       s.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state, i.hidden] }]
    end,
    alerts: ScheduledSmartAlert.where(context_type: %w[Assignment AssignmentOverride], context_id: asgs.map(&:id)).order(:context_id)
                               .map { |a| [a.context_type, names[a.context_id], ts.call(a.due_at)] },
    subs: Submission.where(assignment_id: asgs.map(&:id)).order(:assignment_id, :user_id)
                    .map { |x| [names[x.assignment_id], names[x.user_id], x.workflow_state, ts.call(x.cached_due_date)] },
    progressions: ContextModuleProgression.joins(:context_module).where(context_modules: { context_id: course.id }).order(:user_id)
                                          .map { |p| [names[p.user_id], p.current, p.workflow_state] },
    jobs: Delayed::Job.where("created_at >= ?", since).order(:id).map { |j| [j.tag, j.strand && norm.call(j.strand)] }
                      .select { |j| j.inspect.match?(/course|a_|t_|q_|p_|s1|s2|teacher/) }.sort_by(&:inspect)
  }
end

# Rails writes a loaded record's changed attributes first in its YAML (versions,
# stream item data); compare those with their lines sorted, and say so.
def key_order_only(a, b)
  return false unless a.is_a?(Array) && b.is_a?(Array) && a.size == b.size
  a.zip(b).all? do |x, y|
    if x.is_a?(String) && y.is_a?(String) && x.start_with?("---")
      x.lines.sort == y.lines.sort
    elsif x.is_a?(Array)
      key_order_only(x, y)
    else
      x == y
    end
  end
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].size})"
  elsif key_order_only(r[k], u[k])
    puts "DB OK   #{k} (#{r[k].size}, YAML key order differs)"
  else
    bad += 1
    r[k].zip(u[k]).each_with_index do |(a, b), i|
      next if a == b
      if a.is_a?(Array) && a.size == 3 && a[2].is_a?(String) && b.is_a?(Array)
        puts "DB DIFF #{k}[#{i}] #{a[0]} v#{a[1]}"
        a[2].lines.zip(b[2].to_s.lines).each_with_index { |(x, y), j| puts "   L#{j}: R=#{x.inspect} U=#{y.inspect}" if x != y }
      elsif a.is_a?(Array) && a[1].is_a?(Hash) && b.is_a?(Array) && b[1].is_a?(Hash)
        puts "DB DIFF #{k}[#{i}] #{a[0]}"
        (a[1].keys | b[1].keys).each { |c| puts "   #{c}: rails=#{a[1][c].inspect} rust=#{b[1][c].inspect}" if a[1][c] != b[1][c] }
        puts "   rest: rails=#{a[2..].inspect} rust=#{b[2..].inspect}" if a[2..] != b[2..]
      else
        puts "DB DIFF #{k}[#{i}]\n  rails: #{a.inspect}\n  rust : #{b.inspect}"
      end
    end
    puts "DB DIFF #{k} sizes #{r[k].size} vs #{u[k].size}" if r[k].size != u[k].size
  end
end
puts "DB SUMMARY: #{bad} diffs"
puts "STATE_OK" if bad.zero?
