-- The current roster, prior intervals, visible head and page share one statement snapshot.
WITH authorized_group AS MATERIALIZED (
    SELECT g.tenant_id, g.app_id, g.id, 'chat:' || g.id::text AS conversation_id
    FROM ab_im.chats g
    JOIN ab_im.chat_participants roster
      ON (roster.tenant_id, roster.app_id, roster.chat_id) = (g.tenant_id, g.app_id, g.id)
     AND roster.user_id = $3
    WHERE g.tenant_id = $1 AND g.app_id = $2 AND g.id = $4
      AND g.deleted_at IS NULL AND g.migrated_to_channel_id IS NULL
      AND EXISTS (SELECT 1 FROM mp_im.read_protocol_user_profile($1, $2, $3))
      AND EXISTS (
          SELECT 1 FROM ab_im.group_member_period open_period
          WHERE (open_period.tenant_id, open_period.app_id, open_period.peer_id)
                = (g.tenant_id, g.app_id, g.id)
            AND open_period.peer_type = 'chat' AND open_period.user_id = $3
            AND open_period.state = 'joined' AND open_period.left_pts IS NULL
      )
),
periods AS MATERIALIZED (
    SELECT p.joined_pts, COALESCE(p.left_pts, 9223372036854775807) AS last_pts
    FROM authorized_group g
    JOIN ab_im.group_member_period p
      ON (p.tenant_id, p.app_id, p.peer_id) = (g.tenant_id, g.app_id, g.id)
    WHERE p.peer_type = 'chat' AND p.user_id = $3
      AND (p.left_pts IS NOT NULL OR p.state = 'joined')
),
head AS (
    SELECT COALESCE((
        SELECT max(last_message.conv_seq)
        FROM periods p
        CROSS JOIN LATERAL (
            SELECT m.conv_seq FROM ab_im.im_messages m
            WHERE (m.tenant_id, m.app_id, m.conversation_id) = (g.tenant_id, g.app_id, g.conversation_id)
              AND m.group_pts > p.joined_pts AND m.group_pts <= p.last_pts
            ORDER BY m.group_pts DESC
            LIMIT 1
        ) last_message
    ), 0) AS top_conv_seq
    FROM authorized_group g
),
visible AS NOT MATERIALIZED (
    SELECT m.conv_seq, m.date, m.envelope, m.reply_count, m.as_of_conv_seq,
           m.edited_content, m.edit_date_ms, m.edit_revision, m.retracted_at_conv_seq
    FROM authorized_group g
    JOIN ab_im.im_messages m USING (tenant_id, app_id, conversation_id)
    WHERE EXISTS (
        SELECT 1 FROM periods p
        WHERE m.group_pts > p.joined_pts AND m.group_pts <= p.last_pts
    )
)
SELECT head.top_conv_seq,
       COALESCE(page.conv_seq, 0) AS conv_seq,
       COALESCE(page.date, to_timestamp(0)) AS date,
       COALESCE(page.envelope, ''::bytea) AS envelope,
       COALESCE(page.reply_count, 0) AS reply_count,
       COALESCE(page.as_of_conv_seq, 0) AS as_of_conv_seq,
       page.edited_content, COALESCE(page.edit_date_ms, 0) AS edit_date_ms,
       COALESCE(page.edit_revision, 0) AS edit_revision,
       COALESCE(page.retracted_at_conv_seq, 0) AS retracted_at_conv_seq
FROM head
LEFT JOIN LATERAL (
    (SELECT * FROM visible WHERE conv_seq <= LEAST(head.top_conv_seq, $5)
     ORDER BY conv_seq DESC LIMIT $6)
    UNION ALL
    (SELECT * FROM visible WHERE conv_seq > $7 AND conv_seq <= head.top_conv_seq
     ORDER BY conv_seq LIMIT $8)
) page ON true
ORDER BY page.conv_seq DESC NULLS LAST
