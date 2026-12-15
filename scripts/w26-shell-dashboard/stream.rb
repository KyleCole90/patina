# A remote discussion for a student on the default shard. Use the sibling
# schema created by the w25 shard seed, without changing the course's shard.
course = Course.find_by!(name: "Biology")
student = User.find_by!(name: "Student One")
teacher = User.find_by!(name: "Teacher One")
topic = course.discussion_topics.create!(title: "Other shard", message: "Discuss", user: teacher)
StreamItem.generate_all(topic, [student.id])
item = StreamItem.find_by!(asset_type: "DiscussionTopic", asset_id: topic.id)
instance = student.stream_item_instances.find_by!(stream_item_id: item.id)
shard = Shard.find_by!(name: "canvas_test_shard_1")
conn = ActiveRecord::Base.connection
id = conn.select_value(<<~SQL)
  INSERT INTO canvas_test_shard_1.stream_items
    (data, created_at, updated_at, context_type, context_id, asset_type, asset_id, notification_category)
  SELECT data, created_at, updated_at, context_type, #{course.global_id}, asset_type, asset_id, notification_category
  FROM public.stream_items WHERE id = #{item.id} RETURNING id
SQL
instance.update_column(:stream_item_id, id + shard.id * Shard::IDS_PER_SHARD)
puts [instance.id, id, course.global_id].inspect
