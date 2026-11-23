// Correctness probe: every endpoint once per role, before any measuring.
// Writes /out/probe.tsv (endpoint, role, status, body bytes, problem) so a
// later target can be checked for doing the same work; see compare-probe.rb.
// The endpoint's own role must get a good response (lib.js badResponse);
// other roles' statuses are recorded as they come.
import {ENDPOINTS, ROLES, users, request, send, badResponse, rng} from './lib.js'

export const options = {vus: 1, iterations: 1, setupTimeout: '300s'}
const sessions = JSON.parse(open('/out/sessions.json'))

export function setup() {
  const rows = []
  ENDPOINTS.forEach((ep, i) => {
    ROLES.forEach((role, j) => {
      const r = rng(1000 + i * 10 + j)
      const pool = users(role, sessions)
      const user = pool[Math.floor(r() * pool.length)]
      const res = send(request(ep, user, sessions, r, `probe-${i}-${j}`))
      const problem = badResponse(ep, res)
      const own = role === ep.role
      rows.push([
        ep.name,
        role,
        own ? 'own' : 'other',
        res.status,
        (res.body || '').length,
        own && problem ? problem : '-',
      ])
    })
  })
  return {rows}
}

export default function () {}

export function handleSummary(data) {
  const rows = data.setup_data.rows
  const bad = rows.filter(r => r[5] !== '-')
  const header = 'endpoint\trole\trole_kind\tstatus\tbytes\tproblem\n'
  return {
    '/out/probe.tsv': header + rows.map(r => r.join('\t')).join('\n') + '\n',
    stdout: `probe: ${rows.length} requests, ${bad.length} bad on their own role${bad.length ? ': ' + bad.map(r => `${r[0]} ${r[5]}`).join(', ') : ''}\n`,
  }
}
