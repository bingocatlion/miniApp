SELECT roster.user_id
FROM ab_im.im_messages m
JOIN ab_im.chats g ON (g.tenant_id, g.app_id, g.id) = (m.tenant_id, m.app_id, $4)
JOIN ab_im.chat_participants roster
  ON (roster.tenant_id, roster.app_id, roster.chat_id) = (g.tenant_id, g.app_id, g.id)
WHERE (m.tenant_id, m.app_id, m.conversation_id, m.conv_seq) = ($1, $2, $3, $5)
  AND roster.user_id = ANY($6)
  AND ((roster.banned_rights | CASE WHEN roster.role = 'member'
      THEN coalesce(g.banned_rights_default, 0) ELSE 0 END) & 1) = 0
  AND EXISTS (
      SELECT 1 FROM ab_im.group_member_period period
      WHERE (period.tenant_id, period.app_id, period.peer_id, period.user_id) =
          ($1, $2, $4, roster.user_id)
        AND period.peer_type = 'chat'
        AND (period.state = 'joined' OR period.left_pts IS NOT NULL)
        AND m.group_pts > period.joined_pts
        AND (period.left_pts IS NULL OR m.group_pts <= period.left_pts)
  )
ORDER BY roster.user_id
