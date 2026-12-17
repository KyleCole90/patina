# Open-source Canvas leaves shadow synchronization to the deployment.
# Exercise Switchman's implementation as the oracle for the initial copy.
user = User.find_by!(name: "Student One")
user.save_shadow_record(target_shard: Shard.find_by!(database_server_id: "remote7"))
