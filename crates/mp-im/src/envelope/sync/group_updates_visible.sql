SELECT EXISTS (SELECT 1 FROM mp_im.read_protocol_user_profile($1,$2,$3))
    AND NOT EXISTS (
        SELECT 1
        FROM unnest($4::bigint[],$5::bigint[]) AS requested(group_id,conv_seq)
        WHERE NOT EXISTS (
            SELECT 1 FROM ab_im.chats g
            JOIN ab_im.chat_participants p
              ON (p.tenant_id,p.app_id,p.chat_id)=(g.tenant_id,g.app_id,g.id)
             AND p.user_id=$3
            JOIN ab_im.im_conversations c
              ON (c.tenant_id,c.app_id,c.chat_id)=(g.tenant_id,g.app_id,g.id)
             AND c.kind=2
            JOIN ab_im.im_messages m
              ON (m.tenant_id,m.app_id,m.conversation_id)=(c.tenant_id,c.app_id,c.conversation_id)
             AND m.conv_seq=requested.conv_seq
            WHERE g.tenant_id=$1 AND g.app_id=$2 AND g.id=requested.group_id
              AND g.deleted_at IS NULL AND g.migrated_to_channel_id IS NULL
              AND (p.banned_rights & 1)=0
              AND (p.role<>'member' OR (coalesce(g.banned_rights_default,0) & 1)=0)
              AND EXISTS (
                  SELECT 1 FROM ab_im.group_member_period current_member
                  WHERE current_member.tenant_id=$1 AND current_member.app_id=$2
                    AND current_member.peer_type='chat' AND current_member.peer_id=g.id
                    AND current_member.user_id=$3 AND current_member.state='joined'
                    AND current_member.left_pts IS NULL
              )
              AND EXISTS (
                  SELECT 1 FROM ab_im.group_member_period original_period
                  WHERE original_period.tenant_id=$1 AND original_period.app_id=$2
                    AND original_period.peer_type='chat' AND original_period.peer_id=g.id
                    AND original_period.user_id=$3 AND m.group_pts > original_period.joined_pts
                    AND (original_period.state='joined' OR original_period.left_pts IS NOT NULL)
                    AND (original_period.left_pts IS NULL OR m.group_pts <= original_period.left_pts)
              )
        )
    ) AS visible
