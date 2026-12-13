-- Add migration script here
ALTER TABLE products
    ADD COLUMN seller_id UUID
    REFERENCES users(id) ON DELETE RESTRICT;

CREATE INDEX products_seller_id_idx ON products (seller_id);