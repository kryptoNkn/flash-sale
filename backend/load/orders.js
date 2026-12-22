import http from 'k6/http';
import exec from 'k6/execution';
import { check } from 'k6';
import { Counter, Trend } from 'k6/metrics';

const profile = __ENV.PROFILE;
const hot = profile === 'hot-stock';

if (!['purchases', 'hot-stock'].includes(profile)) {
  throw new Error('PROFILE must be purchases or hot-stock');
}

if (!__ENV.RUN_ID || !__ENV.TOKENS_FILE) {
  throw new Error('RUN_ID and TOKENS_FILE are required');
}

const tokens = JSON.parse(open(__ENV.TOKENS_FILE));

if (!Array.isArray(tokens) || tokens.length !== 20) {
  throw new Error('Expected tokens for 20 buyers');
}

const created = new Counter('orders_created');
const soldOut = new Counter('orders_sold_out');
const attempts = new Counter('purchase_attempts');
const unexpected = new Counter('unexpected_errors');

const successDuration = new Trend('purchase_success_duration', true);
const rejectionDuration = new Trend('purchase_rejection_duration', true);

const scenario = hot
  ? {
      executor: 'per-vu-iterations',
      vus: 20,
      iterations: 1,
      maxDuration: '20s',
      gracefulStop: '5s',
    }
  : {
      executor: 'constant-arrival-rate',
      rate: Number(__ENV.RATE || '10'),
      timeUnit: '1s',
      duration: __ENV.DURATION || '60s',
      preAllocatedVUs: 20,
      maxVUs: 20,
      gracefulStop: '5s',
    };

export const options = {
  scenarios: { orders: scenario },
  thresholds: {
    checks: ['rate==1'],
    http_req_failed: ['rate==0'],
    purchase_attempts: [hot ? 'count==20' : 'count>0'],
    orders_created: [hot ? 'count==5' : 'count>0'],
    orders_sold_out: [hot ? 'count==15' : 'count==0'],
    ...(!hot ? { dropped_iterations: ['count==0'] } : {}),
  },
  summaryTrendStats: ['avg', 'med', 'p(95)', 'p(99)', 'max'],
};

const expectedStatuses = hot
  ? http.expectedStatuses(201, 409)
  : http.expectedStatuses(201);

export default function () {
  const iteration = exec.scenario.iterationInTest;
  const number = hot ? 1001 : (iteration % 1000) + 1;

  const skuId =
    `40000000-0000-0000-0000-${String(number).padStart(12, '0')}`;

  const warehouseId = '50000000-0000-0000-0000-000000000001';
  const token = tokens[(exec.vu.idInTest - 1) % tokens.length];

  const response = http.post(
    `${__ENV.BASE_URL}/orders`,
    JSON.stringify({
      idempotency_key: `${__ENV.RUN_ID}:${iteration}`,
      items: [{
        sku_id: skuId,
        warehouse_id: warehouseId,
        quantity: 1,
      }],
    }),
    {
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${token}`,
      },
      timeout: '3s',
      redirects: 0,
      responseCallback: expectedStatuses,
      tags: { name: 'POST /orders', profile },
    },
  );

  let body = null;
  try {
    body = response.json();
  } catch (_) {
    body = null;
  }

  const success =
    response.status === 201 &&
    body &&
    typeof body.id === 'string' &&
    Array.isArray(body.items) &&
    body.items.length === 1 &&
    body.items[0].sku_id === skuId &&
    body.items[0].warehouse_id === warehouseId &&
    body.items[0].quantity === 1;

  const rejection =
    hot &&
    response.status === 409 &&
    body &&
    body.error === 'not enough stock';

  attempts.add(1);
  unexpected.add(success || rejection ? 0 : 1);
  created.add(success ? 1 : 0);
  soldOut.add(rejection ? 1 : 0);

  if (success) successDuration.add(response.timings.duration);
  if (rejection) rejectionDuration.add(response.timings.duration);

  check(response, {
    'expected purchase outcome': () => Boolean(success || rejection),
  });
}

export function handleSummary(data) {
  return {
    [__ENV.SUMMARY_PATH]: JSON.stringify({
      profile: { name: profile, scenario },
      result: data,
    }, null, 2),
    stdout: `Summary saved to ${__ENV.SUMMARY_PATH}\n`,
  };
}
