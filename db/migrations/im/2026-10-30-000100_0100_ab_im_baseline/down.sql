-- Reverts 0100_ab_im_baseline: drops schema ab_im with every IM object (core tables are outside it).
-- Roles are cluster-wide and stay (db/roles.sql).
DROP SCHEMA ab_im CASCADE;
