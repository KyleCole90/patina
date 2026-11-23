// Poll the target until the first good response to the first mix endpoint
// (an authenticated API read), every 50 ms for up to 10 minutes. run.sh
// starts this before it starts the server, and subtracts the container's
// start time from first_success_ms.
import http from 'k6/http'
import {sleep} from 'k6'
import {ENDPOINTS, users, request, badResponse, rng} from './lib.js'

export const options = {vus: 1, iterations: 1, setupTimeout: '610s'}

export function setup() {
  const ep = ENDPOINTS[0]
  const req = request(ep, users(ep.role)[0], {}, rng(1), 'startup')
  req.params.timeout = '2s'
  const deadline = Date.now() + 600000
  let attempts = 0
  while (Date.now() < deadline) {
    attempts += 1
    const res = http.request(req.method, req.url, req.body, req.params)
    if (!badResponse(ep, res)) return {first_success_ms: Date.now(), attempts, endpoint: ep.name}
    sleep(0.05)
  }
  return {first_success_ms: null, attempts, endpoint: ep.name}
}

export default function () {}

export function handleSummary(data) {
  return {'/out/startup-poll.json': JSON.stringify(data.setup_data)}
}
