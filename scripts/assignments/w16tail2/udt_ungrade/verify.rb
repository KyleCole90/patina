# frozen_string_literal: true
require "json"
setup = JSON.parse(ENV.fetch("FIXTURES"))

def state(e)
  since = Time.zone.parse(e["since"])
  course = Course.find(e["course_id"])
  asg = Assignment.find(e["asg_id"])
  dt = DiscussionTopic.find(e["dt_id"])
  names = {}
  e.each { |k, v| names[v] = k if v.is_a?(Integer) }
  ovs = AssignmentOverride.where("assignment_id = ? OR discussion_topic_id = ?", asg.id, dt.id).order(:id).to_a
  ovs.each_with_index { |o, i| names[o.id] = "ov#{i}" }
  norm = lambda do |str|
    str.to_s.gsub(/^(lti_context_id|anonymous_id|lti_id|uuid): \S+$/, "\\1: X")
       .gsub(/(course|assignment|discussion_topic|user)_(\d+)/) { "#{$1}_#{names[$2.to_i] || 'N'}" }
       .gsub(/#{Time.now.utc.strftime('%Y-%m-%d')} [\d:.]+ Z/, "NOW")
       .gsub(/\b\d+\b/) { |d| names[d.to_i] || (d.size > 2 ? "N" : d) }
  end
  ts = ->(t) { t&.utc&.iso8601 }
  recent = ->(t) { t && t >= since }
  {
    asg: [asg.workflow_state, asg.title, asg.description, recent.call(asg.updated_at)],
    topic: [dt.assignment_id, dt.old_assignment_id.present?, dt.title, dt.message, recent.call(dt.updated_at)],
    asg_versions: Version.where(versionable_type: "Assignment", versionable_id: asg.id).order(:number)
                         .map { |v| [v.number, norm.call(v.yaml).lines.sort] },
    ovs: ovs.map { |o| [names[o.assignment_id], names[o.discussion_topic_id], o.set_type, o.workflow_state, o.title,
                        ts.call(o.due_at), o.due_at_overridden, o.all_day, ts.call(o.unlock_at), ts.call(o.lock_at),
                        o.assignment_version,
                        o.assignment_override_students.order(:user_id).map { |x| [names[x.user_id], names[x.assignment_id], names[x.discussion_topic_id], x.workflow_state] }] },
    ov_versions: Version.where(versionable_type: "AssignmentOverride", versionable_id: ovs.map(&:id)).order(:versionable_id, :number)
                        .map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml).lines.sort] },
    scores: Score.joins(:enrollment).where(enrollments: { course_id: course.id }).order("enrollments.user_id", :course_score, :assignment_group_id)
                 .map { |s| [names[s.enrollment.user_id], s.course_score, s.workflow_state, s.current_points, s.final_points] },
    alerts: ScheduledSmartAlert.where(context_type: %w[Assignment AssignmentOverride], context_id: [asg.id] + ovs.map(&:id))
                               .order(:context_type, :context_id).map { |a| [a.context_type, names[a.context_id], ts.call(a.due_at)] },
  }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k}"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect[0, 500]}\n  rust : #{u[k].inspect[0, 500]}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
puts "STATE_OK" if bad.zero?
