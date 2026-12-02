# frozen_string_literal: true
require "json"
setup = JSON.parse(ENV.fetch("FIXTURES"))

def state(e)
  since = Time.zone.parse(e["since"])
  course = Course.find(e["course_id"])
  asgs = AbstractAssignment.where(context: course).order(:title, :sub_assignment_tag).to_a
  topics = course.discussion_topics.order(:title).to_a
  names = {}
  e.each { |k, v| names[v] = k if v.is_a?(Integer) }
  asgs.each { |a| names[a.id] = "a_#{a.title}_#{a.sub_assignment_tag}" }
  topics.each { |t| names[t.id] = "t_#{t.title}" }
  ovs = AssignmentOverride.where(assignment_id: asgs.map(&:id)).order(:assignment_id, :set_type, :id).to_a
  ovs.each_with_index { |o, i| names[o.id] = "ov#{i}" }
  norm = lambda do |str|
    str.to_s.gsub(/^(lti_context_id|anonymous_id|lti_id|uuid): \S+$/, "\\1: X")
       .gsub(/(course|assignment|discussion_topic|user)_(\d+)/) { "#{$1}_#{names[$2.to_i] || 'N'}" }
       .gsub(/#{Time.now.utc.strftime('%Y-%m-%d')} [\d:.]+ Z/, "NOW")
       .gsub(/\b\d+\b/) { |d| names[d.to_i] || (d.size > 2 ? "N" : d) }
  end
  ts = ->(t) { t&.utc&.iso8601 }
  recent = ->(t) { t && t >= since }
  askip = %w[id created_at updated_at lti_context_id context_id assignment_group_id root_account_id parent_assignment_id]
  {
    asgs: asgs.map { |a| [names[a.id], a.attributes.except(*askip).transform_values { |x| x.is_a?(Time) ? ts.call(x) : x }, recent.call(a.updated_at)] },
    topics: topics.map { |t| [names[t.id], ts.call(t.unlock_at), ts.call(t.lock_at), ts.call(t.delayed_post_at), t.reply_to_entry_required_count, recent.call(t.updated_at)] },
    versions: Version.where(versionable_type: "Assignment", versionable_id: asgs.map(&:id)).order(:versionable_id, :number)
                     .map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml).lines.sort] }.sort_by(&:inspect),
    ovs: ovs.map { |o| [names[o.assignment_id], o.set_type, names[o.set_id], o.workflow_state, ts.call(o.due_at), o.due_at_overridden, o.all_day,
                        ts.call(o.unlock_at), o.unlock_at_overridden, ts.call(o.lock_at), o.lock_at_overridden, o.assignment_version,
                        o.assignment_override_students.order(:user_id).map { |x| [names[x.user_id], x.workflow_state] }] },
    ovv: Version.where(versionable_type: "AssignmentOverride", versionable_id: ovs.map(&:id)).order(:versionable_id, :number)
                .map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml).lines.sort] },
    subs: Submission.where(assignment_id: asgs.map(&:id)).order(:assignment_id, :user_id)
                    .map { |x| [names[x.assignment_id], names[x.user_id], x.workflow_state, ts.call(x.cached_due_date)] },
    scores: Score.joins(:enrollment).where(enrollments: { course_id: course.id }).order("enrollments.user_id", :course_score, :assignment_group_id)
                 .map { |s| [names[s.enrollment.user_id], s.course_score, s.workflow_state, s.current_points, s.final_points] },
    alerts: ScheduledSmartAlert.where(context_type: %w[Assignment SubAssignment AssignmentOverride], context_id: asgs.map(&:id) + ovs.map(&:id))
                               .order(:context_type, :context_id).map { |a| [a.context_type, names[a.context_id], ts.call(a.due_at)] },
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
      puts "DB DIFF #{k}[#{i}]\n  rails: #{a.inspect[0, 400]}\n  rust : #{b.inspect[0, 400]}"
    end
    puts "DB DIFF #{k} sizes #{r[k].size} vs #{u[k].size}" if r[k].size != u[k].size
  end
end
puts "DB SUMMARY: #{bad} diffs"
puts "STATE_OK" if bad.zero?
