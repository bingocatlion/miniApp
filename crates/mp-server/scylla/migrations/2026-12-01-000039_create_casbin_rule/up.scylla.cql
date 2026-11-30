-- The compatibility host loads policies during startup. The repository removes them by id.
CREATE TABLE IF NOT EXISTS casbin_rule (
    id uuid PRIMARY KEY,
    ptype text,
    v0 text,
    v1 text,
    v2 text,
    v3 text,
    v4 text,
    v5 text
);
