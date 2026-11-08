-- Add migration script here
CREATE TABLE orders (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    customer_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    idempotency_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    total_price NUMERIC NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT orders_total_price_non_negative CHECK (total_price >= 0),
    CONSTRAINT orders_customer_idempotency_key UNIQUE (customer_id, idempotency_key)
);