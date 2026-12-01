# side SIDE USER_ID COURSE_ID: the ErrorReports the side's requests wrote, process facts and ids masked
side() {
  local u=$2 c=$3
  q "SELECT message, category, backtrace IS NOT NULL, email, user_agent, request_method, user_id = $u, account_id IS NOT NULL, url, data FROM error_reports WHERE user_id = $u ORDER BY id" |
    sed -e "s/$c/C/g" -e "s/$u/U/g" -e 's/teacher[ab]@/teacher@/g' \
        -e 's/request_id: .*/request_id: R/' -e 's/hostname: .*/hostname: H/' -e 's/pid: [0-9]*/pid: P/' \
        -e 's/^  hash: .*/  hash: H/'
}
