# frozen_string_literal: true
# Verify DB state parity after Wave 11 CreateDiscussionEntry Gate 1 run.
require "json"

s = JSON.parse(File.read(ARGV[0]))
r_env, u_env = s["rails"], s["rust"]

def norm_msg(msg, env)
  return nil unless msg
  out = msg.dup
  %w[teacher_id student_id student2_id].each do |k|
    out.gsub!("data-mention=\"#{env[k]}\"", "data-mention=\"<#{k}>\"")
  end
  out
end

def snapshot(env)
  umap = {
    env["teacher_id"] => :teacher,
    env["student_id"] => :student,
    env["student2_id"] => :student2,
    env["student3_id"] => :student3,
    env["student4_id"] => :student4
  }
  out = {}
  %w[topic_id post_first_id with_att_topic_id graded_topic_id g_child_id ck_id].each do |tk|
    dt = DiscussionTopic.find(env[tk])
    entries = dt.discussion_entries.order(:id).map do |e|
      msi = StreamItem.find_by(asset_type: "DiscussionEntry", asset_id: e.id)
      msi_info = if msi
                   ar = msi.data
                   {
                     title: ar.title&.sub(/ [ru]\z/, " <env>"),
                     msg: norm_msg(ar.message, env),
                     instances: msi.stream_item_instances.order(:user_id).map { |i| [umap[i.user_id], i.workflow_state, i.hidden] }
                   }
                 end
      {
        user: umap[e.user_id],
        msg: norm_msg(e.message, env),
        mentions: e.mentions.order(:user_id).map { |m| [umap[m.user_id], m.workflow_state] },
        mention_si: msi_info,
        versions: e.discussion_entry_versions.order(:version).map { |v| [v.version, umap[v.user_id], norm_msg(v.message, env)] },
        deps: e.discussion_entry_participants.order(:user_id).map { |p| [umap[p.user_id], p.workflow_state] }
      }
    end
    si = StreamItem.find_by(asset_type: "DiscussionTopic", asset_id: dt.id)
    si_info = if si
                ar = si.data
                {
                  total_root: ar.total_root_discussion_entries,
                  root_msgs: ar.root_discussion_entries.map { |e| norm_msg(e.message, env) },
                  att_name: ar.attachment&.display_name,
                  can_see: ar.instance_variable_get(:@attributes)["user_ids_that_can_see_responses"]&.value&.map { |id| umap[id] }&.sort_by(&:to_s),
                  instances: si.stream_item_instances.order(:user_id).map { |i| [umap[i.user_id], i.workflow_state, i.hidden] }
                }
              end
    out[tk] = { entries: entries, si: si_info }
  end
  asgn = Assignment.find(env["asgn_id"])
  out["submissions"] = asgn.submissions.order(:user_id).map do |sub|
    [umap[sub.user_id], sub.workflow_state, sub.submission_type, !sub.attachment_ids.blank?,
     sub.attachment_ids.to_s.split(",").size, sub.attempt, sub.submitted_at.present?, sub.cached_due_date&.iso8601, sub.posted_at.present?,
     sub.late_policy_status, sub.seconds_late_override, sub.grade, sub.score, sub.grade_matches_current_submission,
     sub.versions.count, sub.lti_user_id.present?, sub.root_account_id.present?]
  end
  ck_parent = Assignment.find(env["ck_asgn_id"])
  cks = [["ck_parent", ck_parent]] + ck_parent.sub_assignments.order(:sub_assignment_tag).map { |sa| ["ck_#{sa.sub_assignment_tag}", sa] }
  ([["submissions", asgn], ["g_submissions", Assignment.find(env["g_asgn_id"])]] + cks).each do |key, a|
    out[key] = a.submissions.order(:user_id).map do |sub|
      [umap[sub.user_id], sub.workflow_state, sub.submission_type, sub.group_id.present?,
       Attachment.where(id: sub.attachment_ids.to_s.split(",")).order(:id).pluck(:display_name),
       sub.attachment_associations.order(:id).map { |aa| [aa.attachment.display_name, aa.user_id, aa.context_concern, aa.root_account_id.present?] },
       sub.attempt, sub.submitted_at.present?, sub.posted_at.present?, sub.versions.count, sub.processed]
    end
  end
  sub_ids = asgn.submissions.pluck(:id)
  out["sub_jobs"] = Delayed::Job.where("handler LIKE ? OR handler LIKE ?", "%clear_todo_list_cache%", "%context_module_action%")
                                .select { |j| sub_ids.any? { |i| j.handler.include?("Submission #{i}\n") } || j.handler.include?("Course #{asgn.context_id}\n") }
                                .map { |j| j.handler.gsub(/\d+/, "N") + j.singleton.to_s.gsub(/\d+/, "N") }.sort
  out
end

rs = snapshot(r_env)
us = snapshot(u_env)
bad = 0
rs.each_key do |k|
  if rs[k] == us[k]
    puts "SAME #{k}"
  else
    bad += 1
    puts "DIFF #{k}"
    puts "  RAILS: #{rs[k].inspect}"
    puts "  RUST : #{us[k].inspect}"
  end
end
puts "DB ROWS: #{bad.zero? ? 'equal' : "#{bad} differ"}"
exit(bad.zero? ? 0 : 1)
