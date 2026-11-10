-- Add migration script here
CREATE INDEX sales_active_idx ON sales (starts_at, ends_at);