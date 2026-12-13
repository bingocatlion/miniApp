DROP FUNCTION ab_im.active_web_push_subscriptions(uuid,bigint,bigint);
DROP FUNCTION ab_im.retire_web_push_subscription(uuid,bigint,bigint,bigint,uuid);
DROP FUNCTION ab_im.bind_web_push_subscription(uuid,bigint,bigint,bigint,uuid,uuid,uuid,bytea);
DROP TABLE ab_im.web_push_subscriptions;
