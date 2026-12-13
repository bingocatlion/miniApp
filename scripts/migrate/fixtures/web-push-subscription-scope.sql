\set ON_ERROR_STOP on
\set tenant '11111111-1111-4111-8111-111111111111'
\set other_tenant '22222222-2222-4222-8222-222222222222'
\set host '33333333-3333-4333-8333-333333333333'
\set account '44444444-4444-4444-8444-444444444444'
\set device_key '55555555-5555-4555-8555-555555555555'
\set original_session '66666666-6666-4666-8666-666666666666'
\set renewed_session '77777777-7777-4777-8777-777777777777'
\set original_version '88888888-8888-4888-8888-888888888888'
\set renewed_version '99999999-9999-4999-8999-999999999999'
\set next_version 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'

-- The fixtures are isolated from application data. Exercise SQL as the gateway's restricted role.
BEGIN;
CREATE FUNCTION pg_temp.require(p_case text, p_truth boolean) RETURNS text LANGUAGE plpgsql AS $$
BEGIN
    IF p_truth IS DISTINCT FROM true THEN
        RAISE EXCEPTION 'Web Push subscription contract failed: %', p_case;
    END IF;
    RETURN p_case;
END;
$$;
INSERT INTO public.tenants(id, name, domain) VALUES
    (:'tenant', 'Web Push', 'push.example.test'),
    (:'other_tenant', 'Other tenant', 'other-push.example.test');
INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
    VALUES (:'host', :'tenant', 'host_push_fixture', 'Web Push fixture', ARRAY['web']);
INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
    VALUES (:'tenant', 901, :'host', 'production');
INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source)
    VALUES (:'account', :'tenant', 'web_push_fixture_user', 'native');
INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id)
    VALUES (:'account', :'tenant', 9007199254740993);
INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id,platform)
    VALUES (:'device_key', :'tenant', :'host', decode(repeat('aa',32),'hex'),
        decode(repeat('bb',32),'hex'), :'account', 'web');
INSERT INTO ab_im.device_ids(device_id,created_at,updated_at,device_key_id)
    VALUES (19, 0, 0, :'device_key');
INSERT INTO mp_auth.device_session(token_hash,tenant_id,device_key_id,user_id,expires_at,im_session_id)
    VALUES (decode(repeat('cc',32),'hex'), :'tenant', :'device_key', :'account',
        now() + interval '1 hour', :'original_session');

SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id', :'tenant', true);
SELECT pg_temp.require('live device session can bind a subscription',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'original_session',
        NULL,:'original_version',decode(repeat('dd',32),'hex')));
SELECT pg_temp.require('a replay retains the original sealed data',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'original_session',
        NULL,:'original_version',decode(repeat('ee',32),'hex')));
SELECT pg_temp.require('only the verified account receives its exact subscription',
    (SELECT count(*) = 1 AND bool_and(subscription_version = :'original_version'
        AND sealed_subscription = decode(repeat('dd',32),'hex'))
       FROM ab_im.active_web_push_subscriptions(:'tenant',901,9007199254740993)));
SELECT pg_temp.require('user, host and device identity must all match',
    NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740994,19,:'original_session',
        NULL,:'next_version',decode(repeat('dd',32),'hex'))
    AND NOT ab_im.bind_web_push_subscription(:'tenant',902,9007199254740993,19,:'original_session',
        NULL,:'next_version',decode(repeat('dd',32),'hex'))
    AND NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,20,:'original_session',
        NULL,:'next_version',decode(repeat('dd',32),'hex')));
SELECT set_config('ab.tenant_id', :'other_tenant', true);
SELECT pg_temp.require('gateway role cannot read a different tenant',
    (SELECT count(*) = 0 FROM ab_im.active_web_push_subscriptions(:'tenant',901,9007199254740993)));
SELECT pg_temp.require('gateway role cannot bind a different tenant',
    NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'original_session',
        NULL,:'next_version',decode(repeat('dd',32),'hex')));

RESET ROLE;
INSERT INTO mp_auth.device_session(token_hash,tenant_id,device_key_id,user_id,created_at,expires_at,im_session_id)
    VALUES (decode(repeat('ff',32),'hex'), :'tenant', :'device_key', :'account',
        clock_timestamp(), now() + interval '1 hour', :'renewed_session');
SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id', :'tenant', true);
SELECT pg_temp.require('a different live session cannot displace the current binding without a version',
    NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        NULL,:'renewed_version',decode(repeat('ee',32),'hex')));
SAVEPOINT browser_reopen;
SELECT pg_temp.require('a newer session cannot transfer on the wrong prior version',
    NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        :'next_version',:'renewed_version',decode(repeat('ee',32),'hex')));
SELECT pg_temp.require('a newer session with the prior version can transfer a live binding',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        :'original_version',:'renewed_version',decode(repeat('ee',32),'hex')));
SELECT pg_temp.require('a transferred version retains its ciphertext on replay and supersedes the original',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        :'original_version',:'renewed_version',decode(repeat('dd',32),'hex'))
    AND (SELECT count(*) = 1 AND bool_and(auth_session_id = :'renewed_session'
        AND subscription_version = :'renewed_version' AND sealed_subscription = decode(repeat('ee',32),'hex'))
       FROM ab_im.active_web_push_subscriptions(:'tenant',901,9007199254740993)));
SELECT pg_temp.require('the live original session cannot transfer back or retire the new binding',
    NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'original_session',
        :'renewed_version',:'next_version',decode(repeat('dd',32),'hex'))
    AND NOT ab_im.retire_web_push_subscription(:'tenant',901,9007199254740993,19,:'original_version'));
ROLLBACK TO SAVEPOINT browser_reopen;
RELEASE SAVEPOINT browser_reopen;
RESET ROLE;
UPDATE mp_auth.device_session SET revoked_at = now() WHERE im_session_id = :'original_session';
SET LOCAL ROLE ab_im_app;
SELECT pg_temp.require('a renewed device login does not revive its prior session subscription',
    (SELECT count(*) = 0 FROM ab_im.active_web_push_subscriptions(:'tenant',901,9007199254740993)));
SELECT pg_temp.require('renewed session can bind after the old session is revoked',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        NULL,:'renewed_version',decode(repeat('ee',32),'hex')));
SELECT pg_temp.require('a late provider response cannot retire the newer subscription',
    NOT ab_im.retire_web_push_subscription(:'tenant',901,9007199254740993,19,:'original_version'));
SELECT pg_temp.require('current version can be disabled',
    ab_im.retire_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_version'));
SELECT pg_temp.require('a replay cannot resurrect a disabled version',
    NOT ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        NULL,:'renewed_version',decode(repeat('ee',32),'hex')));
SELECT pg_temp.require('a deliberate enable uses the new version and the previous fence',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        :'renewed_version',:'next_version',decode(repeat('ab',32),'hex')));
SELECT pg_temp.require('a retried enable accepts its already active replacement version',
    ab_im.bind_web_push_subscription(:'tenant',901,9007199254740993,19,:'renewed_session',
        :'renewed_version',:'next_version',decode(repeat('ab',32),'hex')));
SELECT pg_temp.require('only the latest version is eligible',
    (SELECT count(*) = 1 AND bool_and(device_id = 19 AND subscription_version = :'next_version')
       FROM ab_im.active_web_push_subscriptions(:'tenant',901,9007199254740993)));
SELECT pg_temp.require('the live browser bearer resolves its own current subscription',
    (SELECT count(*) = 1 AND bool_and(user_id = 9007199254740993 AND device_id = 19
       AND auth_session_id = :'renewed_session' AND subscription_version = :'next_version' AND enabled)
     FROM mp_im.read_web_push_browser(:'tenant',901,decode(repeat('ff',32),'hex'))));
SELECT pg_temp.require('expired credentials and other host scopes cannot read a binding',
    NOT EXISTS (SELECT 1 FROM mp_im.read_web_push_browser(:'tenant',901,decode(repeat('cc',32),'hex')))
    AND NOT EXISTS (SELECT 1 FROM mp_im.read_web_push_browser(:'tenant',902,decode(repeat('ff',32),'hex'))));
SELECT set_config('ab.tenant_id', :'other_tenant', true);
SELECT pg_temp.require('the browser bearer does not substitute for the tenant scope',
    NOT EXISTS (SELECT 1 FROM mp_im.read_web_push_browser(:'tenant',901,decode(repeat('ff',32),'hex'))));
RESET ROLE;
UPDATE mp_auth.device_key SET platform = 'android' WHERE id = :'device_key';
SET LOCAL ROLE ab_im_app;
SELECT set_config('ab.tenant_id', :'tenant', true);
SELECT pg_temp.require('native platform keys cannot manage browser push',
    NOT EXISTS (SELECT 1 FROM mp_im.read_web_push_browser(:'tenant',901,decode(repeat('ff',32),'hex'))));
ROLLBACK;
