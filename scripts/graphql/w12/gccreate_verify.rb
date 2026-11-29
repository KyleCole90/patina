# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.zone.parse(e["since"])
  course = Course.find(e["course_id"])
  asgs = AbstractAssignment.where(context: course).where("created_at >= ?", since).order(:title, :sub_assignment_tag).to_a
  roots = course.discussion_topics.where("created_at >= ?", since).order(:title).to_a
  topics = roots + DiscussionTopic.where(root_topic_id: roots.map(&:id)).order(:title).to_a
  names = { e["teacher_id"] => "teacher", e["s1_id"] => "s1", e["s2_id"] => "s2", e["course_id"] => "course", e["g1_id"] => "g1",
            e["gc_id"] => "gc", e["gr1_id"] => "gr1", e["gr2_id"] => "gr2" }
  asgs.each { |a| names[a.id] = "a_#{a.title}_#{a.sub_assignment_tag}" }
  names[e["att_id"]] = "att"
  topics.each { |t| names[t.id] = "t_#{t.title}" }
  ovs = AssignmentOverride.where(assignment_id: asgs.map(&:id)).or(AssignmentOverride.where(discussion_topic_id: topics.map(&:id))).order(:assignment_id, :discussion_topic_id, :id).to_a
  ovs.each_with_index { |o, i| names[o.id] = "ov#{i}" }
  norm = lambda do |str|
    str.to_s.gsub(/^(lti_context_id|anonymous_id|lti_id|uuid): \S+$/, "\\1: X")
       .gsub(/\b(teacher|s1|GC) [ru]\b/, "\\1 X")
       .gsub(/(course|assignment|discussion_topic|user)_(\d+)/) { "#{$1}_#{names[$2.to_i] || "N"}" }
       .gsub(/\d{4}-\d\d-\d\d[ T][\d:.]+( ?Z|UTC)?/, "T").gsub(/\b\d+\b/) { |d| names[d.to_i] || "N" }
  end
  canon = lambda do |v|
    case v
    when Hash then v.transform_keys(&:to_s).except("context_code").transform_values { |x| canon.call(x) }.sort.to_h
    when Array then v.map { |x| canon.call(x) }
    when Time, DateTime, ActiveSupport::TimeWithZone then "<TS>"
    when Integer then names[v] || (v > 99 ? "N" : v)
    when String then norm.call(v)
    else v
    end
  end
  tsx = ->(h) { h.transform_values { |x| x.is_a?(Time) ? x.utc.iso8601 : x } }
  askip = %w[id created_at updated_at lti_context_id context_id assignment_group_id root_account_id parent_assignment_id]
  tskip = %w[id created_at updated_at attachment_id context_id assignment_id old_assignment_id user_id editor_id root_account_id last_reply_at edited_at posted_at context_code group_category_id root_topic_id subtopics_refreshed_at]
  {
    asgs: asgs.map { |a| [names[a.id], tsx.call(a.attributes.except(*askip)), names[a.assignment_group_id], a.updated_at >= a.created_at] },
    topics: topics.map { |t| [names[t.id], names[t.assignment_id], names[t.old_assignment_id], tsx.call(t.attributes.except(*tskip)), names[t.user_id], names[t.attachment_id], names[t.context_id], names[t.group_category_id], names[t.root_topic_id], t.subtopics_refreshed_at&.utc&.iso8601] },
    mvs: DiscussionTopic::MaterializedView.where(discussion_topic_id: topics.map(&:id)).order(:discussion_topic_id).map { |m| [names[m.discussion_topic_id], m.json_structure] },
    versions: Version.where(versionable_type: "Assignment", versionable_id: asgs.map(&:id)).order(:versionable_id, :number)
                     .map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml)] }.sort_by(&:inspect),
    ovs: ovs.map { |o| [names[o.id], names[o.assignment_id], names[o.discussion_topic_id], o.set_type, o.workflow_state, o.due_at&.utc&.iso8601, o.due_at_overridden, o.title&.gsub(/ [ru]\b/, " X"), o.assignment_version, o.assignment_override_students.map { |x| names[x.user_id] }] },
    ovv: Version.where(versionable_type: "AssignmentOverride", versionable_id: ovs.map(&:id)).order(:versionable_id, :number).map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml)] },
    subs: Submission.where(assignment_id: asgs.map(&:id)).order(:assignment_id, :user_id)
                    .map { |x| [names[x.assignment_id], names[x.user_id], x.workflow_state, x.cached_due_date&.utc&.iso8601, x.anonymous_id.present?, x.lti_id.present?] },
    post_policies: PostPolicy.where(assignment_id: asgs.map(&:id)).order(:assignment_id).map { |p| [names[p.assignment_id], p.post_manually] },
    progresses: Progress.where(context_type: "Course", context_id: e["course_id"]).where("created_at >= ?", since).order(:id).map { |p| [p.tag, p.workflow_state] },
    participants: DiscussionTopicParticipant.where(discussion_topic_id: topics.map(&:id)).order(:discussion_topic_id, :user_id).map { |p| [names[p.discussion_topic_id], names[p.user_id], p.workflow_state, p.subscribed] },
    sis: StreamItem.where(asset_type: "DiscussionTopic", asset_id: topics.map(&:id)).order(:asset_id).map { |si| [names[si.asset_id], canon.call(YAML.unsafe_load(si.read_attribute_before_type_cast("data"))), si.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state] }] },
    scores: Score.joins(:enrollment).where(enrollments: { course_id: e["course_id"] }).order("enrollments.user_id", :assignment_group_id, :course_score)
                 .map { |sc| [names[sc.enrollment.user_id], sc.course_score, names[sc.assignment_group_id], sc.current_score, sc.final_score, sc.workflow_state] },
    assocs: AttachmentAssociation.where(context_type: "DiscussionTopic", context_id: topics.map(&:id)).order(:context_id, :attachment_id).map { |x| [names[x.context_id], names[x.attachment_id], names[x.user_id]] },
    groups: AssignmentGroup.where(id: e["g1_id"]).map { |g| g.updated_at > since },
    jobs: Delayed::Job.where("created_at >= ?", since).order(:id).map { |j| [j.tag, j.strand && norm.call(j.strand)] }
                      .select { |j| j.inspect.match?(/course|a_|t_|s1|s2|gr\d|teacher/) }.sort_by(&:inspect)
  }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].size})"
  else
    bad += 1
    r[k].zip(u[k]).each_with_index do |(a, b), i|
      next if a == b
      if a.is_a?(Array) && a.size == 3 && a[2].is_a?(String) && b.is_a?(Array)
        puts "DB DIFF #{k}[#{i}] #{a[0]} v#{a[1]}"
        a[2].lines.zip(b[2].to_s.lines).each_with_index { |(x, y), j| puts "   L#{j}: R=#{x.inspect} U=#{y.inspect}" if x != y }
      else
        puts "DB DIFF #{k}[#{i}]\n  rails: #{a.inspect}\n  rust : #{b.inspect}"
      end
    end
    puts "DB DIFF #{k} sizes #{r[k].size} vs #{u[k].size}" if r[k].size != u[k].size
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
