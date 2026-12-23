-- Milliseconds from the call to the first generated token. Null when the
-- reply was not streamed or nothing was generated.
ALTER TABLE request_logs ADD COLUMN ttft_ms BIGINT;
