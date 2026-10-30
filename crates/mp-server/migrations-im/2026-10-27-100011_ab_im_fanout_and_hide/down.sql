-- Reverts 2026-10-27-100011_ab_im_fanout_and_hide.
DROP TABLE IF EXISTS ab_im.im_message_hidden;
DROP TABLE IF EXISTS ab_im.fanout_lane;
DROP TABLE IF EXISTS ab_im.fanout_job;
DROP TABLE IF EXISTS ab_im.delivery_outbox;
