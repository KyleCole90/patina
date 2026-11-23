# Runs under `rails runner` after world_policy.rb, once per model (POLICY_MODEL).
# Records Rails' policy answers into canvas_policy_files for differential_files.rs.

MODEL = ENV.fetch("POLICY_MODEL").constantize
R = Random.new(Integer(ENV.fetch("POLICY_SEED", "4242")) + MODEL.name.sum)
SINGLES_PER_PAIR = 2
CHECK_POLICY_SHARE = 0.2
conn = ActiveRecord::Base.connection

def insert(conn, table, rows)
  rows.each_slice(1000) do |slice|
    values = slice.map { |r| "(#{r.map { |v| conn.quote(v) }.join(",")})" }.join(",")
    conn.execute("INSERT INTO public.#{table} VALUES #{values}")
  end
end

def text_array(list) = "{#{list.map { |r| %("#{r}") }.join(",")}}"

if MODEL == Folder
  flags = RoleOverride.permissions.values.filter_map { |d| d[:account_allows]&.source_location }.flat_map do |file, line|
    File.readlines(file)[line - 1].scan(/feature_(?:enabled|allowed)\?\(:(\w+)\)|exists\?\(:(\w+)\)/).flatten.compact
  end
  flags = (flags + %w[
    course_navigation_and_feature_options_permissions
    allow_limited_access_for_students
    horizon_course_setting
    self_signup_deadline
    differentiated_files
    deprecate_uuid_in_files_api
    file_association_access
    disable_adding_uuid_verifier_in_api
    files_a11y_rewrite
    files_a11y_folder_duplicates
  ]).uniq.sort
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
    RequestCache.clear
    granted = MODEL.find(id).rights_status(user).select { |_, v| v }.keys.map(&:to_s).sort
    answers << [MODEL.name, id, user&.id || 0, text_array(granted)]

    if R.rand < CHECK_POLICY_SHARE
      AdheresToPolicy::Cache.clear
      RequestCache.clear
      policy = MODEL.find(id).check_policy(user).map(&:to_s).sort
      mismatches << [id, user&.id, :check_policy, policy - granted, granted - policy] if policy != granted
    end

    rights.sample(SINGLES_PER_PAIR, random: R).each do |right|
      AdheresToPolicy::Cache.clear
      RequestCache.clear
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
