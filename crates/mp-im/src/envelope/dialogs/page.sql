WITH visible AS (
    SELECT d.tenant_id, d.app_id, d.conversation_id, c.user_lo, c.user_hi,
           0::bigint AS basic_group_id, 0::bigint AS info_rev,
           date_trunc('milliseconds', greatest(d.sort_date, c.top_date)) AS sort_key,
           c.top_conv_seq, c.top_date, d.read_inbox_max_conv_seq, d.read_outbox_max_conv_seq,
           d.unread_count, d.unread_mentions_count, d.pinned_order
    FROM ab_im.im_dialogs d
    JOIN ab_im.im_conversations c USING (tenant_id, app_id, conversation_id)
    WHERE d.tenant_id = $1 AND d.app_id = $2 AND d.user_id = $3
      AND c.policy = 1 AND $3 IN (c.user_lo, c.user_hi)
      AND (NOT $4 OR d.pinned_order IS NULL)
      AND ($8::text[] IS NULL OR d.conversation_id = ANY($8))
      AND ($9::uuid IS NULL OR c.push_ref = $9)
    UNION ALL
    SELECT g.tenant_id, g.app_id, 'chat:' || g.id::text, 0, 0,
           g.id, g.revision, date_trunc('milliseconds', g.created_at),
           0, NULL, 0, 0, 0, 0, roster.pinned_order
    FROM ab_im.chat_participants roster
    JOIN ab_im.chats g
      ON (g.tenant_id, g.app_id, g.id) = (roster.tenant_id, roster.app_id, roster.chat_id)
    WHERE $10::boolean
      AND roster.tenant_id = $1 AND roster.app_id = $2 AND roster.user_id = $3
      AND g.deleted_at IS NULL AND g.migrated_to_channel_id IS NULL
      AND (NOT $4 OR roster.pinned_order IS NULL)
      AND EXISTS (SELECT 1 FROM mp_im.read_protocol_user_profile($1, $2, $3))
      AND EXISTS (
          SELECT 1 FROM ab_im.group_member_period p
          WHERE (p.tenant_id, p.app_id, p.peer_id) = (g.tenant_id, g.app_id, g.id)
            AND p.peer_type = 'chat' AND p.user_id = $3
            AND p.state = 'joined' AND p.left_pts IS NULL
      )
), page AS (
    SELECT * FROM visible
    WHERE $5::timestamptz IS NULL OR (sort_key, conversation_id) < ($5, $6)
    ORDER BY sort_key DESC, conversation_id DESC
    LIMIT $7
)
SELECT page.*, message.envelope AS top_envelope,
       coalesce(mark.unread, EXISTS (
           SELECT 1 FROM ab_im.user_privacy_rules legacy
           WHERE (legacy.tenant_id, legacy.app_id, legacy.owner_user_id) = (page.tenant_id, page.app_id, $3)
             AND legacy.privacy_key = $11 AND legacy.rule_variant = unread_key.value
       )) AS unread_mark,
       coalesce(message.reply_count, 0) AS reply_count,
       coalesce(message.as_of_conv_seq, 0) AS as_of_conv_seq,
       message.edited_content, coalesce(message.edit_date_ms, 0) AS edit_date_ms,
       coalesce(message.edit_revision, 0) AS edit_revision,
       coalesce(message.retracted_at_conv_seq, 0) AS retracted_at_conv_seq
FROM page
CROSS JOIN LATERAL (SELECT CASE WHEN page.basic_group_id > 0 THEN 'peer:chat:' || page.basic_group_id::text
                                WHEN page.user_lo = $3 THEN 'peer:user:' || page.user_hi::text
                                ELSE 'peer:user:' || page.user_lo::text END AS value) unread_key
LEFT JOIN ab_im.dialog_unread_marks mark
  ON (mark.tenant_id, mark.app_id, mark.owner_user_id) = (page.tenant_id, page.app_id, $3)
 AND mark.mark_key = unread_key.value
LEFT JOIN ab_im.im_messages message
  ON page.basic_group_id = 0
 AND (message.tenant_id, message.app_id, message.conversation_id, message.conv_seq) =
     (page.tenant_id, page.app_id, page.conversation_id, page.top_conv_seq)
ORDER BY page.sort_key DESC, page.conversation_id DESC
