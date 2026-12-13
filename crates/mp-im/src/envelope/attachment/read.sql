-- A file becomes readable when a canonical visible message references it.
SELECT f.byte_size,f.mime_type,f.original_name,f.sha256::bytea
FROM ab_im.im_attachment_objects f
WHERE f.tenant_id=$1 AND f.app_id=$2 AND f.id=$4 AND f.verified_at IS NOT NULL
  AND EXISTS (SELECT 1 FROM mp_im.read_protocol_user_profile($1,$2,$3))
  AND EXISTS (
      SELECT 1
      FROM ab_im.im_messages m
      JOIN ab_im.im_conversations c USING (tenant_id,app_id,conversation_id)
      WHERE (m.tenant_id,m.app_id) = (f.tenant_id,f.app_id)
        AND ((m.conversation_id,m.attachment_id) = (f.conversation_id,f.id)
             OR m.forwarded_attachment_id = f.id)
        AND c.policy=1
        AND (
          (c.kind=1 AND $3 IN (c.user_lo,c.user_hi) AND EXISTS (
              SELECT 1 FROM ab_im.im_dialogs d
              WHERE (d.tenant_id,d.app_id,d.conversation_id,d.user_id)
                    = (m.tenant_id,m.app_id,m.conversation_id,$3)
          ))
          OR
          (c.kind=2 AND EXISTS (
              SELECT 1 FROM ab_im.chats g
              JOIN ab_im.chat_participants roster
                ON (roster.tenant_id,roster.app_id,roster.chat_id,roster.user_id)
                   = (g.tenant_id,g.app_id,g.id,$3)
              WHERE (g.tenant_id,g.app_id,g.id)=(m.tenant_id,m.app_id,c.chat_id)
                AND g.deleted_at IS NULL AND g.migrated_to_channel_id IS NULL
                AND ((roster.banned_rights | CASE WHEN roster.role='member'
                      THEN COALESCE(g.banned_rights_default,0) ELSE 0 END) & 1)=0
                AND EXISTS (
                    SELECT 1 FROM ab_im.group_member_period current_period
                    WHERE (current_period.tenant_id,current_period.app_id,current_period.peer_id,current_period.user_id)
                          = (g.tenant_id,g.app_id,g.id,$3)
                      AND current_period.peer_type='chat' AND current_period.state='joined'
                      AND current_period.left_pts IS NULL
                )
                AND EXISTS (
                    SELECT 1 FROM ab_im.group_member_period history_period
                    WHERE (history_period.tenant_id,history_period.app_id,history_period.peer_id,history_period.user_id)
                          = (g.tenant_id,g.app_id,g.id,$3)
                      AND history_period.peer_type='chat'
                      AND (history_period.left_pts IS NOT NULL OR history_period.state='joined')
                      AND m.group_pts>history_period.joined_pts
                      AND (history_period.left_pts IS NULL OR m.group_pts<=history_period.left_pts)
                )
          ))
        )
  )
