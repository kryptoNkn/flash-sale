SELECT 
    s.id AS sale_id,
    s.title AS sale_title,
    COUNT(DISTINCT oi.order_id) AS orders_count,
    COALESCE(SUM(oi.quantity), 0::bigint) AS sold_quantity,
    COALESCE(
        SUM(oi.quantity * oi.unit_price),
        0::numeric
    ) AS ordered_amount
FROM sales AS s
LEFT JOIN products AS p ON p.sale_id = s.id
LEFT JOIN sku AS sk ON sk.product_id = p.id
LEFT JOIN order_items AS oi ON oi.sku_id = sk.id
GROUP BY s.id, s.title, s.created_at
ORDER BY s.created_at DESC, s.id DESC;