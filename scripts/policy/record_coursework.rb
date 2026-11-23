# Runs under `rails runner` after world_coursework.rb, once per model (POLICY_MODEL).
# Records Rails' answers into canvas_policy_coursework for the Rust differential test.

# Ensure STI subclasses are loaded before the first policy query (test env has eager_load = false).
StudentViewEnrollment
Announcement

MODEL = ENV.fetch("POLICY_MODEL").constantize
R = Random.new(Integer(ENV.fetch("POLICY_SEED", "4242")) + MODEL.name.sum)
SINGLES_PER_PAIR = 2
CHECK_POLICY_SHARE = 0.1
conn = ActiveRecord::Base.connection

def insert(conn, table, rows)
  rows.each_slice(1000) do |slice|
    values = slice.map { |r| "(#{r.map { |v| conn.quote(v) }.join(",")})" }.join(",")
    conn.execute("INSERT INTO public.#{table} VALUES #{values}")
  end
end

def text_array(list) = "{#{list.map { |r| %("#{r}") }.join(",")}}"

if MODEL == Assignment
  flags = RoleOverride.permissions.values.filter_map { |d| d[:account_allows]&.source_location }.flat_map do |file, line|
    File.readlines(file)[line - 1].scan(/feature_(?:enabled|allowed)\?\(:(\w+)\)|exists\?\(:(\w+)\)/).flatten.compact
  end
  flags = (flags + %w[
    course_navigation_and_feature_options_permissions
    allow_limited_access_for_students
    horizon_course_setting
    peer_review_allocation_and_grading
    deprioritize_section_overrides_for_nonactive_enrollments
    visibility_performance_improvements
  ]).uniq.sort
  insert(conn, "policy_features", Account.order(:id).to_a.product(flags).map do |a, f|
    known = Feature.exists?(f)
    [a.id, f, known && a.feature_enabled?(f), known && a.feature_allowed?(f), known]
  end)
end

users = [nil] + User.order(:id).to_a
rights = MODEL.policy.available_rights.map(&:to_s).sort
insert(conn, "policy_rights", rights.map { |r| [MODEL.name, r] })

ids = if MODEL == Submission
        interesting = Submission.where("workflow_state <> 'unsubmitted' OR excused = true OR posted_at IS NOT NULL OR grading_period_id IS NOT NULL OR turnitin_data IS NOT NULL")
                                .order(:id).pluck(:id)
        rest = (Submission.order(:id).pluck(:id) - interesting).sample(25, random: R)
        (interesting.first(70) + rest).uniq.sort
      else
        MODEL.order(:id).pluck(:id)
      end
mismatches = []
answers = []
singles = []
started = Time.now

ids.each do |id|
  users.each do |user|
    user = User.find(user.id) if user
    AdheresToPolicy::Cache.clear
    RequestCache.clear if defined?(RequestCache)
    obj = MODEL.find(id)
    granted = obj.rights_status(user).select { |_, v| v }.keys.map(&:to_s).sort
    answers << [MODEL.name, id, user&.id || 0, text_array(granted)]

    if R.rand < CHECK_POLICY_SHARE
      AdheresToPolicy::Cache.clear
      RequestCache.clear if defined?(RequestCache)
      policy = MODEL.find(id).check_policy(user).map(&:to_s).sort
      mismatches << [id, user&.id, :check_policy, policy - granted, granted - policy] if policy != granted
    end

    rights.sample(SINGLES_PER_PAIR, random: R).each do |right|
      AdheresToPolicy::Cache.clear
      RequestCache.clear if defined?(RequestCache)
      one = MODEL.find(id).grants_right?(user && User.find(user.id), right.to_sym)
      mismatches << [id, user&.id, right, one] if one != granted.include?(right)
      singles << [MODEL.name, id, user&.id || 0, right, one]
    end
  end
end

insert(conn, "policy_answers", answers)
insert(conn, "policy_single", singles)
puts "#{MODEL.name}: #{answers.size} pairs x #{rights.size} rights = #{answers.size * rights.size} triples " \
     "(#{(Time.now - started).round}s)"

if mismatches.any?
  puts "#{MODEL.name}: Rails disagrees with itself on #{mismatches.size} answers:"
  mismatches.first(20).each { |m| puts "  #{m.inspect}" }
  exit 1
end
