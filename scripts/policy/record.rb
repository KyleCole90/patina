# Runs under `rails runner` after world.rb, once per model (POLICY_MODEL), in
# its own process so no in-process cache from building the world survives.
# world.sh runs the three models in parallel. Records Rails' answers into
# canvas_policy_test for the Rust differential test (crates/policy/tests):
#
#   policy_rights(model, right)        every right the model's policy names
#   policy_answers(model, object_id, user_id, granted)
#                                      rights_status for every right, per
#                                      (object, user); user_id 0 is nil
#   policy_single(model, object_id, user_id, right, granted)
#                                      grants_right? on a fresh object, for a
#                                      sample of triples
#   policy_features(account_id, flag, enabled, allowed, known)
#                                      the feature flags the rules read
#
# check_policy (on a share of pairs) and grants_right? (on the singles) are
# compared with rights_status here, so Rust only has to match rights_status.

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

if MODEL == Account
  # feature flags read by account_allows procs and by the model rules
  flags = RoleOverride.permissions.values.filter_map { |d| d[:account_allows]&.source_location }.flat_map do |file, line|
    File.readlines(file)[line - 1].scan(/feature_(?:enabled|allowed)\?\(:(\w+)\)|exists\?\(:(\w+)\)/).flatten.compact
  end
  flags = (flags + %w[course_navigation_and_feature_options_permissions allow_limited_access_for_students
                      horizon_course_setting]).uniq.sort
  insert(conn, "policy_features", Account.order(:id).to_a.product(flags).map do |a, f|
    known = Feature.exists?(f)
    [a.id, f, known && a.feature_enabled?(f), known && a.feature_allowed?(f), known]
  end)
end

users = [nil] + User.order(:id).to_a
rights = MODEL.policy.available_rights.map(&:to_s).sort
insert(conn, "policy_rights", rights.map { |r| [MODEL.name, r] })
mismatches = []
answers = []
singles = []
started = Time.now
MODEL.order(:id).pluck(:id).each do |id|
  users.each do |user|
    user = User.find(user.id) if user
    AdheresToPolicy::Cache.clear
    granted = MODEL.find(id).rights_status(user).select { |_, v| v }.keys.map(&:to_s).sort
    answers << [MODEL.name, id, user&.id || 0, text_array(granted)]

    if R.rand < CHECK_POLICY_SHARE
      AdheresToPolicy::Cache.clear
      policy = MODEL.find(id).check_policy(user).map(&:to_s).sort
      mismatches << [id, user&.id, :check_policy, policy - granted, granted - policy] if policy != granted
    end

    rights.sample(SINGLES_PER_PAIR, random: R).each do |right|
      AdheresToPolicy::Cache.clear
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
