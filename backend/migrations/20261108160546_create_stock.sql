-- Add migration script here
CREATE TABLE stock (
    sku_id UUID  NOT NULL REFERENCES sku(id) ON DELETE RESTRICT,
    warehouse_id UUID NOT NULL REFERENCES warehouses(id) ON DELETE RESTRICT,
    available_quantity INTEGER NOT NULL,

    PRIMARY KEY (sku_id, warehouse_id),
    CONSTRAINT stock_available_quantity_non_negative CHECK (available_quantity >= 0)
);

CREATE INDEX stock_warehouse_id_idx ON stock(warehouse_id);