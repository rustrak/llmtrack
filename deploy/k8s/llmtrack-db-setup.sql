-- ============================================================
-- LLMTrack Database Setup for CloudNativePG
-- Run these commands sequentially in psql connected to the primary pod.
-- ============================================================

-- 1. Connect to the default 'postgres' database first, then run:

CREATE DATABASE llmtrack;
CREATE USER llmtrack_user WITH PASSWORD '<YOUR_PASSWORD_HERE>';
GRANT ALL PRIVILEGES ON DATABASE llmtrack TO llmtrack_user;

-- 2. Now connect to the new database:
--    \c llmtrack

GRANT USAGE ON SCHEMA public TO llmtrack_user;
GRANT CREATE ON SCHEMA public TO llmtrack_user;
ALTER SCHEMA public OWNER TO llmtrack_user;

-- 3. Set default schema search path
ALTER USER llmtrack_user SET search_path TO public;
