// The measured workload: VUS closed-loop users, each sending the weighted
// endpoint mix back to back (no think time) for DURATION. Every response is
// checked; any bad one counts in `unexpected`, which makes the run INVALID.
// Writes the full k6 summary to /out/$LABEL.json.
import {Counter} from 'k6/metrics'
import {ENDPOINTS, ROLES, users, request, send, badResponse, rng} from './lib.js'

const sessions = JSON.parse(open('/out/sessions.json'))
const POOLS = Object.fromEntries(ROLES.map(role => [role, users(role, sessions)]))
const TOTAL = ENDPOINTS.reduce((s, ep) => s + ep.weight, 0)
const unexpected = new Counter('unexpected')

// Thresholds that always pass, so the summary carries per-endpoint trends.
const thresholds = {unexpected: ['count>=0']}
for (const ep of ENDPOINTS) thresholds[`http_req_duration{name:${ep.name}}`] = ['max>=0']

export const options = {
  scenarios: {
    mix: {
      executor: 'constant-vus',
      vus: Number(__ENV.VUS),
      duration: __ENV.DURATION,
      gracefulStop: '30s',
    },
  },
  thresholds,
  summaryTrendStats: ['avg', 'min', 'med', 'p(90)', 'p(95)', 'p(99)', 'max', 'count'],
  discardResponseBodies: false,
}

let r
let n = 0
let warned = 0
export default function () {
  r = r || rng(Number(__ENV.RUN_SEED) * 100003 + __VU)
  let x = r() * TOTAL
  const ep = ENDPOINTS.find(e => (x -= e.weight) < 0) || ENDPOINTS[ENDPOINTS.length - 1]
  const pool = POOLS[ep.role]
  const user = pool[Math.floor(r() * pool.length)]
  n += 1
  const res = send(request(ep, user, sessions, r, `${__ENV.LABEL}-${__VU}-${n}`))
  const problem = badResponse(ep, res)
  if (problem) {
    unexpected.add(1, {name: ep.name, problem})
    if (warned++ < 5) console.warn(`${ep.name}: ${problem} ${res.url}`)
  }
}

export function handleSummary(data) {
  return {[`/out/${__ENV.LABEL}.json`]: JSON.stringify(data, null, 1)}
}
