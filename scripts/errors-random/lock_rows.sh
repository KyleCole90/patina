# side SIDE USER_ID COURSE_ID: the ErrorReports the side's requests wrote, process facts and ids masked
side() {
  local u=$2 c=$3
  q "SELECT message, category, backtrace IS NOT NULL, email, user_agent, request_method, user_id = $u, account_id IS NOT NULL, url, data FROM error_reports WHERE user_id = $u ORDER BY id" |
    sed -e "s/$c/C/g" -e "s/$u/U/g" -e 's/teacher[ab]@/teacher@/g' \
        -e 's/request_id: .*/request_id: R/' -e 's/hostname: .*/hostname: H/' -e 's/pid: [0-9]*/pid: P/' \
        -e 's/^  hash: .*/  hash: H/' -e 's#discussion_topics/[0-9]*#discussion_topics/T#' -e 's/topic_id: "[0-9]*"/topic_id: "T"/'
  q "SELECT title, locked, workflow_state, lock_at IS NULL, updated_at = created_at FROM discussion_topics WHERE context_id = $c ORDER BY id" | sed "s/ [ab]|/|/"
}
