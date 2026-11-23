// Log every pool user in through the target's own /login/canvas form and
// write their session cookies to /out/sessions.json, for the page loads in
// probe.js and load.js. API requests use the seeded access tokens instead.
import http from 'k6/http'
import {BASE, ROLES, users} from './lib.js'

export const options = {vus: 1, iterations: 1, setupTimeout: '300s'}

const PROXY = {'X-Forwarded-Proto': 'https'}
const cookieHeader = res =>
  Object.entries(res.cookies)
    .map(([k, v]) => `${k}=${v[0].value}`)
    .join('; ')

export function setup() {
  const sessions = {}
  const failures = []
  for (const role of ROLES) {
    for (const u of users(role)) {
      const form = http.get(`${BASE}/login/canvas`, {headers: PROXY, tags: {name: 'login'}})
      const token = (form.body || '').match(/name="authenticity_token" value="([^"]+)"/)
      const res = http.post(
        `${BASE}/login/canvas`,
        {
          authenticity_token: token ? token[1] : '',
          'pseudonym_session[unique_id]': u.login,
          'pseudonym_session[password]': u.password,
        },
        {headers: {...PROXY, Cookie: cookieHeader(form)}, redirects: 0, tags: {name: 'login'}},
      )
      if (res.status === 302 && /login_success=1/.test(res.headers.Location || '')) {
        sessions[u.id] = cookieHeader(res)
      } else {
        failures.push(`${u.login}: ${res.status}`)
      }
    }
  }
  return {sessions, failures}
}

export default function () {}

export function handleSummary(data) {
  const {sessions, failures} = data.setup_data
  return {
    '/out/sessions.json': JSON.stringify(sessions),
    stdout: `logged in ${Object.keys(sessions).length} users, ${failures.length} failures ${failures.slice(0, 5).join(' ')}\n`,
  }
}
