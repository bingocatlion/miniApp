-- A mini-app writer checks category membership without reading other platform settings.
CREATE FUNCTION mp_miniapp.category_is_allowed(p_category text)
RETURNS boolean LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1 FROM mp_platform.platform_settings
        WHERE key = 'categories' AND jsonb_typeof(value) = 'array' AND value ? p_category
    );
$$;

REVOKE EXECUTE ON FUNCTION mp_miniapp.category_is_allowed(text) FROM PUBLIC;
