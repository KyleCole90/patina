# frozen_string_literal: true
# Verify DB state parity after CreateDiscussionTopic Gate 1 run.
require "json"

s = JSON.parse(File.read(ARGV[0]))
r_env, u_env = s["rails"], s["rust"]

def snapshot(env)
  umap = { env["teacher_id"] => :teacher, env["student_id"] => :student, env["outsider_id"] => :outsider }
  smap = { env["sec1_id"] => :sec1, env["sec2_id"] => :sec2 }
  topics = DiscussionTopic.where(
    "(context_type = 'Course' AND context_id IN (?, ?)) OR (context_type = 'Group' AND context_id = ?)",
    env["course_id"], env["course_no_anon_id"], env["group_id"]
  ).order(:id).map do |t|
    si = StreamItem.find_by(asset_type: "DiscussionTopic", asset_id: t.id)
    si_info = si && {
      title: si.data.title,
      instances: si.stream_item_instances.order(:user_id).map { |i| [umap[i.user_id], i.workflow_state, i.hidden] }
    }
    {
      title: t.title, message: t.message, kind: t.type, ws: t.workflow_state,
      user: umap[t.user_id], disc_type: t.discussion_type,
      rip: t.require_initial_post, anon: t.anonymous_state, is_anon: t.is_anonymous_author,
      rating: t.allow_rating, graders_rate: t.only_graders_can_rate,
      pod: t.podcast_enabled, pod_stu: t.podcast_has_student_posts,
      locked: t.locked, exp: t.expanded, exp_lock: t.expanded_locked,
      so: t.sort_order, so_lock: t.sort_order_locked,
      dp: t.delayed_post_at&.iso8601, lock_at: t.lock_at&.iso8601, todo: t.todo_date&.iso8601,
      att: !t.attachment_id.nil?, is_sec: t.is_section_specific,
      secs: t.discussion_topic_section_visibilities.active.pluck(:course_section_id).map { |x| smap[x] }.sort,
      dtps: t.discussion_topic_participants.order(:user_id).map { |p| [umap[p.user_id], p.workflow_state, p.unread_entry_count, p.subscribed] },
      has_mv: !DiscussionTopic::MaterializedView.find_by(discussion_topic_id: t.id).nil?,
      si: si_info
    }
  end
  teacher = User.find(env["teacher_id"])
  { topics: topics, ann_unlocked_pref: teacher.preferences[:create_announcements_unlocked] }
end

rs = snapshot(r_env)
us = snapshot(u_env)
if rs == us
  puts "SAME (#{rs[:topics].size} topics)"
  puts "DB ROWS: equal"
else
  puts "DIFF"
  rs[:topics].zip(us[:topics]).each_with_index do |(rt, ut), i|
    next if rt == ut
    puts "  topic[#{i}] RAILS: #{rt.inspect}"
    puts "  topic[#{i}] RUST : #{ut.inspect}"
  end
  if rs[:ann_unlocked_pref] != us[:ann_unlocked_pref]
    puts "  pref RAILS=#{rs[:ann_unlocked_pref].inspect} RUST=#{us[:ann_unlocked_pref].inspect}"
  end
  puts "DB ROWS: differ"
  exit 1
end
