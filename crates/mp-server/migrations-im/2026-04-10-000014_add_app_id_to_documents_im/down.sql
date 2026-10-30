-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002: documents belongs to the im set).

DROP INDEX IF EXISTS idx_documents_app_id;
DROP INDEX IF EXISTS idx_documents_app_id_creator;
ALTER TABLE documents DROP COLUMN IF EXISTS app_id;
