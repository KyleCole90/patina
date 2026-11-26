# frozen_string_literal: true
# Verify DB state parity after CreateDiscussionEntry Gate 1 run.
require "json"

s = JSON.parse(File.read(ARGV[0]))
r_env, u_env = s["rails"], s["rust"]

def snapshot(env)
  umap = {
    env["teacher_id"] => :teacher,
    env["student_id"] => :student,
    env["outsider_id"] => :outsider
  }
  out = {}
  %w[topic_id locked_topic_id anon_topic_id no_att_topic_id not_threaded_id].each do |tk|
    dt = DiscussionTopic.find(env[tk])
    entries = dt.discussion_entries.order(:id).map do |e|
      {
        user: umap[e.user_id],
        msg: e.message,
        parent: e.parent_id ? (e.parent_id == env["e1_id"] || e.parent_id == env["nt_e1_id"] ? :e1 : :other) : nil,
        root: e.root_entry_id ? (e.root_entry_id == env["e1_id"] || e.root_entry_id == env["nt_e1_id"] ? :e1 : :other) : nil,
        depth: e.depth,
        att: !e.attachment_id.nil?,
        quoted: !e.quoted_entry_id.nil?,
        anon: e.is_anonymous_author,
        ws: e.workflow_state,
        has_lti: !e.lti_id.nil?,
        versions: e.discussion_entry_versions.order(:version).map { |v| [v.version, umap[v.user_id], v.message] },
        deps: e.discussion_entry_participants.order(:user_id).map { |p| [umap[p.user_id], p.workflow_state, !p.read_at.nil?] }
      }
    end
    dtps = dt.discussion_topic_participants.order(:user_id).map do |p|
      [umap[p.user_id], p.unread_entry_count, p.workflow_state, p.subscribed]
    end
    si = StreamItem.find_by(asset_type: "DiscussionTopic", asset_id: dt.id)
    si_info = if si
                ar = si.data # proves Rails reconstitutes the YAML cleanly!
                {
                  total_root: ar.total_root_discussion_entries,
                  root_msgs: ar.root_discussion_entries.map(&:message),
                  instances: si.stream_item_instances.order(:user_id).map { |i| [umap[i.user_id], i.workflow_state, i.hidden] }
                }
              end
    mv_jobs = Delayed::Job.where(singleton: "materialized_discussion:#{dt.id}").count
    out[tk] = { entries: entries, dtps: dtps, si: si_info, mv_jobs: mv_jobs }
  end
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
