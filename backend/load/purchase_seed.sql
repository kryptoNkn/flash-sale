BEGIN;

DO $$
BEGIN
    IF current_database() <> 'flashsale_loadtest' THEN
        RAISE EXCEPTION 'Requires flashsale_loadtest';
    END IF;

    IF EXISTS (SELECT 1 FROM orders) THEN
        RAISE EXCEPTION 'Run base seed before purchase seed';
    END IF;
END;
$$;

UPDATE stock
SET available_quantity = CASE
    WHEN sku_id = '40000000-0000-0000-0000-000000001001'::uuid
        THEN 5
    ELSE 100000
END
WHERE sku_id BETWEEN
    '40000000-0000-0000-0000-000000000001'::uuid
    AND '40000000-0000-0000-0000-000000001001'::uuid;

UPDATE products p
SET stock = s.available_quantity
FROM sku k
JOIN stock s ON s.sku_id = k.id
WHERE p.id = k.product_id;

COMMIT;

ANALYZE;