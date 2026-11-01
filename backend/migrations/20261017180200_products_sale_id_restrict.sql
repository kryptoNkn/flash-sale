-- Add migration script here
ALTER TABLE products DROP CONSTRAINT products_sale_id_fkey;
ALTER TABLE products ADD CONSTRAINT products_sale_id_fkey FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE RESTRICT;