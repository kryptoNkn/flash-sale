\set ON_ERROR_STOP on

\if :{?from_at}
\else
\set from_at '-infinity'
\endif

\if :{?to_at}
\else
\set to_at 'infinity'
\endif

\if :{?min_sold_quantity}
\else
\set min_sold_quantity 0
\endif

SELECT
    (
        :'from_at'::timestamptz < :'to_at'::timestamptz
        AND :'min_sold_quantity'::bigint >= 0
    ) AS report_filters_valid
\gset

\if :report_filters_valid
\else
DO $$
BEGIN
    RAISE EXCEPTION
        'Expected from_at < to_at and min_sold_quantity >= 0';
END;
$$;
\endif

WITH period_items AS (
    SELECT
        p.sale_id,
        oi.order_id,
        oi.quantity,
        oi.unit_price
    FROM orders AS o
    JOIN order_items AS oi ON oi.order_id = o.id
    JOIN sku AS sk ON sk.id = oi.sku_id
    JOIN products AS p ON p.id = sk.product_id
    WHERE o.created_at >= :'from_at'::timestamptz
      AND o.created_at < :'to_at'::timestamptz
)
SELECT
    s.id AS sale_id,
    s.title AS sale_title,
    COUNT(DISTINCT pi.order_id) AS orders_count,
    COALESCE(SUM(pi.quantity), 0::bigint) AS sold_quantity,
    COALESCE(
        SUM(pi.quantity * pi.unit_price),
        0::numeric
    ) AS ordered_amount
FROM sales AS s
LEFT JOIN period_items AS pi ON pi.sale_id = s.id
GROUP BY s.id, s.title, s.created_at
HAVING
    COALESCE(SUM(pi.quantity), 0::bigint)
        >= :'min_sold_quantity'::bigint
ORDER BY s.created_at DESC, s.id DESC;