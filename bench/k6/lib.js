// Shared by login.js, probe.js and load.js: the endpoint mix, the seed
// fixtures, a seeded PRNG, and the one function that turns an endpoint into
// a request. Paths inside the k6 container: /bench is rust/bench, /state is
// $BENCH_STATE, /out is the results dir.
import http from 'k6/http'

export const BASE = __ENV.BASE_URL
export const ENDPOINTS = JSON.parse(open('/bench/endpoints.json')).endpoints
export const FIXTURES = JSON.parse(open('/state/fixtures.json'))
export const ROLES = ['student', 'teacher', 'admin']
const ALL_COURSES = Object.keys(FIXTURES.courses)

// k6 plays the TLS-terminating proxy in front of the app, so the app sees an
// HTTPS request and issues its (secure) session cookies.
const PROXY_HEADERS = {'X-Forwarded-Proto': 'https'}

// mulberry32: the same seed gives the same request sequence on every target.
export function rng(seed) {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}
const pick = (r, xs) => xs[Math.floor(r() * xs.length)]

export function users(role, sessions) {
  return FIXTURES.users[role].filter(
    u => (role === 'admin' || u.course_ids.length > 0) && (!sessions || sessions[u.id]),
  )
}

// Fill an endpoint's placeholders for one user and build the request.
export function request(ep, user, sessions, r, n) {
  const courseIds = user.course_ids.length ? user.course_ids : ALL_COURSES
  const courseId = String(pick(r, courseIds))
  const course = FIXTURES.courses[courseId]
  const values = {
    course: courseId,
    assignment: pick(r, course.assignment_ids),
    topic: pick(r, course.topic_ids),
    student: pick(r, course.student_ids),
    account: FIXTURES.root_account_id,
    start_date: FIXTURES.calendar.start_date,
    end_date: FIXTURES.calendar.end_date,
    grade: Math.floor(r() * 11),
    self: user.id,
    n,
  }
  // The INVALID control: a course id that does not exist, so this endpoint 404s.
  if (ep.name === __ENV.BREAK_ENDPOINT) values.course = '999999999'
  const fill = s => s.replace(/\{(\w+)\}/g, (_, k) => String(values[k]))
  const headers = {...PROXY_HEADERS}
  if (ep.path.startsWith('/api/')) headers.Authorization = `Bearer ${user.token}`
  else headers.Cookie = sessions[user.id]
  let body = null
  if (ep.body) {
    headers['Content-Type'] = 'application/json'
    body = fill(JSON.stringify(ep.body))
  } else if (ep.form) {
    body = Object.fromEntries(Object.entries(ep.form).map(([k, v]) => [k, fill(v)]))
  }
  return {
    method: ep.method,
    url: BASE + fill(ep.path),
    body,
    params: {headers, redirects: 0, tags: {name: ep.name}, timeout: '60s'},
  }
}

export function send(req) {
  return http.request(req.method, req.url, req.body, req.params)
}

// The work happened: an expected status, a body, and for GraphQL data with
// no errors. Returns null when the response is good, else a reason.
export function badResponse(ep, res) {
  if (res.status !== 200) return `status ${res.status}`
  if (!res.body || res.body.length === 0) return 'empty body'
  if (ep.graphql) {
    let doc
    try {
      doc = JSON.parse(res.body)
    } catch (_) {
      return 'graphql: not json'
    }
    if (doc.errors || !doc.data) return 'graphql: errors'
    const payload = Object.values(doc.data)[0]
    if (!payload || (payload.errors && payload.errors.length)) return 'graphql: payload errors'
  }
  return null
}
