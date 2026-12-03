-- Allow the website-serving identity role to read only the public directory keys.
CREATE FUNCTION mp_identity.public_website_setting(p_key text)
RETURNS jsonb LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT value
    FROM mp_platform.platform_settings
    WHERE key = p_key AND p_key IN ('locales', 'announcements');
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.public_website_setting(text) FROM PUBLIC;
