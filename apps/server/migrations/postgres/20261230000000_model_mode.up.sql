-- What a model does (chat, embedding, decisions, rerank...) when an admin says
-- so. Null follows the price list.
ALTER TABLE models ADD COLUMN mode TEXT;
