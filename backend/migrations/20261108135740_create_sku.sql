-- Add migration script here
CREATE TABLE sku(
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    product_id UUID NOT NULL REFERENCES products(id) ON DELETE RESTRICT,
    price NUMERIC NOT NULL,

    CONSTRAINT sku_price_non_negative CHECK (price >= 0)
);

CREATE INDEX sku_product_id_idx ON sku (product_id);