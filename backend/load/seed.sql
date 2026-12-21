BEGIN;

DO $$
BEGIN 
    IF current_database() <> 'flashsale_loadtest' THEN
        RAISE EXCEPTION 'Seed requires flashsale_loadtest database';
    END IF;
END;
$$;

TRUNCATE TABLE
    order_items, orders, stock, sku,
    products, sales, warehouses, users;

INSERT INTO users (
    id, username, email, role, hash_password,
    created_at, updated_at
)
VALUES (
    '10000000-0000-0000-0000-000000000001',
    'load-seller',
    'load-seller@example.test',
    'seller',
    '!',
    '2019-01-01T00:00:00Z',
    '2019-01-01T00:00:00Z'
);

INSERT INTO warehouses (id, name)
VALUES (
    '50000000-0000-0000-0000-000000000001',
    'Load warehouse'
);

INSERT INTO sales (id, title, starts_at, ends_at, created_at)
SELECT 
    ('20000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
    'Load sale ' || n,
    CASE
        WHEN n <= 60 THEN '2020-01-01T00:00:00Z'::timestamptz
        ELSE '2100-01-01T00:00:00Z'::timestamptz
    END,
    CASE
        WHEN n <= 20 THEN '2100-01-01T00:00:00Z'::timestamptz
        WHEN n <= 60 THEN '2021-01-01T00:00:00Z'::timestamptz
        ELSE '2101-01-01T00:00:00Z'::timestamptz
    END,
    '2020-01-01T00:00:00Z'
FROM generate_series(1, 100) AS g(n);

INSERT INTO products (
    id, seller_id, sale_id, title, stock, created_at
)
SELECT
    ('30000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
    '10000000-0000-0000-0000-000000000001'::uuid,
    (
        '20000000-0000-0000-0000-' ||
        lpad((((n - 1) / 100) + 1)::text, 12, '0')
    )::uuid,
    'Load product ' || n,
    100,
    '2020-01-01T00:00:00Z'::timestamptz
        + n * interval '1 millisecond'
FROM generate_series(1, 10000) AS g(n);

INSERT INTO sku (id, product_id, price)
SELECT
    ('40000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
    ('30000000-0000-0000-0000-' || lpad(n::text, 12, '0'))::uuid,
    1000
FROM generate_series(1, 10000) AS g(n);

INSERT INTO stock (sku_id, warehouse_id, available_quantity)
SELECT
    id,
    '50000000-0000-0000-0000-000000000001'::uuid,
    100
FROM sku;

COMMIT;

ANALYZE;

SELECT json_build_object(
    'users', (SELECT count(*) FROM users),
    'warehouses', (SELECT count(*) FROM warehouses),
    'sales', (SELECT count(*) FROM sales),
    'products', (SELECT count(*) FROM products),
    'sku', (SELECT count(*) FROM sku),
    'stock', (SELECT count(*) FROM stock),
    'orders', (SELECT count(*) FROM orders),
    'order_items', (SELECT count(*) FROM order_items),
    'active_products', (
        SELECT count(*)
        FROM products p
        JOIN sales s ON s.id = p.sale_id
        WHERE s.starts_at <= now() AND now() < s.ends_at
    )
);