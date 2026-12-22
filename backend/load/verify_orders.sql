BEGIN;

SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '10s';

DO $$
BEGIN
    IF current_database() <> 'flashsale_loadtest' THEN
        RAISE EXCEPTION 'Requires flashsale_loadtest';
    END IF;
END;
$$;

-- Wait for writers, then hold a consistent state for all checks.
LOCK TABLE stock, orders, order_items IN SHARE MODE;

WITH
input AS (
    SELECT :'profile'::text AS profile
),
sold AS (
    SELECT sku_id, warehouse_id, sum(quantity) AS quantity
    FROM order_items
    GROUP BY sku_id, warehouse_id
),
stock_state AS (
    SELECT
        s.available_quantity,
        coalesce(t.quantity, 0) AS sold,
        CASE
            WHEN p.profile = 'catalog' THEN 100
            WHEN s.sku_id =
                '40000000-0000-0000-0000-000000001001'::uuid
                THEN 5
            WHEN s.sku_id BETWEEN
                '40000000-0000-0000-0000-000000000001'::uuid
                AND '40000000-0000-0000-0000-000000001000'::uuid
                THEN 100000
            ELSE 100
        END AS initial
    FROM stock s
    CROSS JOIN input p
    LEFT JOIN sold t
        ON t.sku_id = s.sku_id
       AND t.warehouse_id = s.warehouse_id
),
order_state AS (
    SELECT
        o.id,
        count(i.id) AS items,
        coalesce(sum(i.quantity), 0) AS quantity
    FROM orders o
    LEFT JOIN order_items i ON i.order_id = o.id
    GROUP BY o.id
)
SELECT json_build_object(
    'profile', (SELECT profile FROM input),
    'stock_rows', (SELECT count(*) FROM stock_state),
    'orders', (SELECT count(*) FROM orders),
    'items', (SELECT count(*) FROM order_items),
    'purchased_units', (
        SELECT coalesce(sum(quantity), 0) FROM order_items
    ),
    'partial_orders', (
        SELECT count(*) FROM order_state
        WHERE items <> 1 OR quantity <> 1
    ),
    'negative_stock_rows', (
        SELECT count(*) FROM stock_state WHERE available_quantity < 0
    ),
    'stock_mismatches', (
        SELECT count(*) FROM stock_state
        WHERE available_quantity::bigint + sold <> initial
    ),
    'invalid_items', (
        SELECT count(*)
        FROM order_items i
        CROSS JOIN input p
        WHERE i.quantity <> 1
           OR i.warehouse_id <>
              '50000000-0000-0000-0000-000000000001'::uuid
           OR p.profile = 'catalog'
           OR (
               p.profile = 'hot-stock'
               AND i.sku_id <>
                   '40000000-0000-0000-0000-000000001001'::uuid
           )
           OR (
               p.profile = 'purchases'
               AND i.sku_id NOT BETWEEN
                   '40000000-0000-0000-0000-000000000001'::uuid
                   AND '40000000-0000-0000-0000-000000001000'::uuid
           )
    ),
    'hot_remaining', (
        SELECT available_quantity FROM stock
        WHERE sku_id = '40000000-0000-0000-0000-000000001001'::uuid
          AND warehouse_id = '50000000-0000-0000-0000-000000000001'::uuid
    )
);

COMMIT;
