# Row diff after batch 1: the undeleted assignment group and the group category, per side.
for side in a b; do
  ag=$(python3 -c "import json;print(json.load(open('$tmp/$name-setup.json'))['$side']['ag'])")
  gc=$(python3 -c "import json;print(json.load(open('$tmp/$name-setup.json'))['$side']['gc'])")
  echo "== $side"; q "SELECT name ~ '^AG [ab]$', workflow_state, position FROM assignment_groups WHERE id=$ag"; q "SELECT name ~ '^GC [ab]$', deleted_at IS NULL FROM group_categories WHERE id=$gc"
done > $tmp/$name-rows.txt
sed -n '/== a/,/== b/p' $tmp/$name-rows.txt | grep -v '^==' > $tmp/$name-rows-a.txt
sed -n '/== b/,$p' $tmp/$name-rows.txt | grep -v '^==' > $tmp/$name-rows-b.txt
cat $tmp/$name-rows.txt; diff $tmp/$name-rows-a.txt $tmp/$name-rows-b.txt && echo "rows: same"
