SELECT m.envelope, m.edited_content, m.date AS sent_at, COALESCE(m.attachment_id, m.forwarded_attachment_id) AS attachment_id,
       COALESCE((SELECT nickname FROM mp_im.read_protocol_user_profile($1,$2,m.sender_user_id)), '') AS author_name
FROM ab_im.im_messages m
JOIN ab_im.im_conversations c USING (tenant_id, app_id, conversation_id)
WHERE m.tenant_id=$1 AND m.app_id=$2 AND m.conversation_id=$4
  AND m.retracted_at_conv_seq = 0
  AND (m.conv_seq,m.sender_user_id,m.random_id)=($5,$6,$7) AND c.policy=1
  AND EXISTS (SELECT 1 FROM mp_im.read_protocol_user_profile($1,$2,$3))
  AND (
    (c.kind=1 AND $3 IN (c.user_lo,c.user_hi) AND EXISTS (
       SELECT 1 FROM ab_im.im_dialogs d
       WHERE (d.tenant_id,d.app_id,d.conversation_id,d.user_id)=($1,$2,m.conversation_id,$3)
    )) OR
    (c.kind=2 AND EXISTS (
       SELECT 1 FROM ab_im.chats g
       JOIN ab_im.chat_participants roster
         ON (roster.tenant_id,roster.app_id,roster.chat_id,roster.user_id)=($1,$2,g.id,$3)
       WHERE (g.tenant_id,g.app_id,g.id)=($1,$2,c.chat_id)
         AND g.deleted_at IS NULL AND g.migrated_to_channel_id IS NULL
         AND ((roster.banned_rights | CASE WHEN roster.role='member'
               THEN COALESCE(g.banned_rights_default,0) ELSE 0 END) & 1)=0
         AND EXISTS (
             SELECT 1 FROM ab_im.group_member_period member
             WHERE (member.tenant_id,member.app_id,member.peer_id,member.user_id)=($1,$2,g.id,$3)
               AND member.peer_type='chat' AND member.state='joined' AND member.left_pts IS NULL
         )
         AND EXISTS (
             SELECT 1 FROM ab_im.group_member_period period
             WHERE (period.tenant_id,period.app_id,period.peer_id,period.user_id)=($1,$2,g.id,$3)
               AND period.peer_type='chat' AND (period.state='joined' OR period.left_pts IS NOT NULL)
               AND m.group_pts > period.joined_pts AND (period.left_pts IS NULL OR m.group_pts <= period.left_pts)
         )
    ))
  )
