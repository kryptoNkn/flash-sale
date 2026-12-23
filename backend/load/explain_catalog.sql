\pset pager off

BEGIN READ ONLY;

SET LOCAL statement_timeout = '10s';
SET LOCAL lock_timeout = '2s';
SET LOCAL timezone = 'UTC';
SET LOCAL plan_cache_mode = 'force_custom_plan';

DO $$
BEGIN
    IF current_database() <> 'flashsale_loadtest' THEN
        RAISE EXCEPTION 'Requires flashsale_loadtest';
    END IF;

    IF (SELECT count(*) FROM products) <> 10000
       OR (SELECT count(*) FROM sales) <> 100 THEN
        RAISE EXCEPTION 'Unexpected dataset: run the load seed first';
    END IF;
END;
$$;

PREPARE catalog_query(bigint, timestamptz) AS
SELECT
    sales.id AS sale_id,
    sales.title AS sale_title,
    sales.starts_at,
    sales.ends_at,
    products.id AS product_id,
    products.title,
    products.stock
FROM products
JOIN sales ON sales.id = products.sale_id
WHERE sales.starts_at <= $2 AND $2 < sales.ends_at
ORDER BY sales.starts_at, products.created_at, products.id
LIMIT $1;

\o /dev/null
EXECUTE catalog_query(50, :'as_of'::timestamptz);
\o

\echo limit=50 as_of=:as_of plan_cache_mode=force_custom_plan

EXPLAIN (ANALYZE, BUFFERS, SETTINGS)
EXECUTE catalog_query(50, :'as_of'::timestamptz);

DEALLOCATE catalog_query;

ROLLBACK;