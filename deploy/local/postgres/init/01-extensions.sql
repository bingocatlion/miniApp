-- Runs once on first start of the local PostgreSQL volume (docker-entrypoint-initdb.d).
-- Extensions required by the migrated backend (pgvector for embeddings, pgcrypto for gen_random_uuid/digest).
CREATE EXTENSION IF NOT EXISTS vector;
CREATE EXTENSION IF NOT EXISTS pgcrypto;
