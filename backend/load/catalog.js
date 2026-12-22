import http from 'k6/http';
import { check } from 'k6';
import { Counter, Trend } from 'k6/metrics';

const unexpected = new Counter('unexpected_errors');
const successDuration = new Trend('catalog_success_duration', true);

const baseUrl = __ENV.BASE_URL || 'http://127.0.0.1:3001';
const rate = Number(__ENV.RATE || '50');
const duration = __ENV.DURATION || '120s';

if (!Number.isInteger(rate) || rate < 1) {
  throw new Error('RATE must be a positive integer');
}

export const options = {
  scenarios: {
    catalog: {
      executor: 'constant-arrival-rate',
      rate,
      timeUnit: '1s',
      duration,
      preAllocatedVUs: 100,
      maxVUs: 100,
      gracefulStop: '5s',
    },
  },

  thresholds: {
    http_req_failed: ['rate==0'],
    checks: ['rate==1'],
    dropped_iterations: ['count==0'],
  },

  summaryTrendStats: [
    'avg', 'med', 'p(90)', 'p(95)', 'p(99)', 'max',
  ],
};

export default function () {
  const response = http.get(`${baseUrl}/catalog?limit=50`, {
    timeout: '3s',
    redirects: 0,
    tags: { name: 'GET /catalog?limit=50' },
  });

  let items = null;

  try {
    items = response.json('items');
  } catch (_) {
    items = null;
  }

  const valid = response.status === 200 &&
    Array.isArray(items) && items.length === 50;

  unexpected.add(valid ? 0 : 1);
  if (valid) successDuration.add(response.timings.duration);

  check(response, {
    'status is 200': (r) => r.status === 200,
    'contains 50 products': () =>
      Array.isArray(items) && items.length === 50,
  });
}

export function handleSummary(data) {
  const path = __ENV.SUMMARY_PATH || 'catalog-summary.json';

  return {
    [path]: JSON.stringify({
      profile: {
        baseUrl,
        rate,
        duration,
        preAllocatedVUs: 100,
        maxVUs: 100,
      },
      result: data,
    }, null, 2),
    stdout: `Summary saved to ${path}\n`,
  };
}
