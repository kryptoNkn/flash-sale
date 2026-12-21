SELECT set_config('load.expected_created', :'created', false);

DO $$
DECLARE
    actual bigint;
BEGIN
    IF current_database() <> 'flashsale_loadtest' THEN
        RAISE EXCEPTION 'Requires flashsale_loadtest';
    END IF;

    SELECT count(*) INTO actual FROM orders;

    IF actual = 0 OR
       actual <> current_setting('load.expected_created')::bigint THEN
        RAISE EXCEPTION 'Order count differs from successful responses';
    END IF;

    IF EXISTS (
        SELECT o.id
        FROM orders o
        LEFT JOIN order_items i ON i.order_id = o.id
        GROUP BY o.id
        HAVING count(i.id) <> 1
            OR coalesce(sum(i.quantity), 0) <> 1
    ) THEN
        RAISE EXCEPTION 'Partial order or unexpected item quantity';
    END IF;

    IF EXISTS (
        SELECT 1
        FROM stock s
        LEFT JOIN (
            SELECT sku_id, warehouse_id, sum(quantity) AS sold
            FROM order_items
            GROUP BY sku_id, warehouse_id
        ) i USING (sku_id, warehouse_id)
        WHERE s.available_quantity < 0
           OR s.available_quantity::bigint + coalesce(i.sold, 0)
              <> CASE
                  WHEN s.sku_id =
                      '40000000-0000-0000-0000-000000001001'::uuid
                      THEN 5
                  WHEN s.sku_id BETWEEN
                      '40000000-0000-0000-0000-000000000001'::uuid
                      AND '40000000-0000-0000-0000-000000001000'::uuid
                      THEN 100000
                  ELSE 100
              END
    ) THEN
        RAISE EXCEPTION 'Stock conservation violated';
    END IF;
END;
$$;

SELECT json_build_object(
    'orders', (SELECT count(*) FROM orders),
    'purchased_units', (
        SELECT coalesce(sum(quantity), 0) FROM order_items
    ),
    'customers', (
        SELECT count(*) FROM users WHERE role = 'customer'
    ),
    'hot_remaining', (
        SELECT available_quantity FROM stock
        WHERE sku_id = '40000000-0000-0000-0000-000000001001'::uuid
          AND warehouse_id = '50000000-0000-0000-0000-000000000001'::uuid
    )
);