ALTER TABLE ab_im.group_member_requests
    DROP CONSTRAINT group_member_requests_operation_kind_check,
    ADD CONSTRAINT group_member_requests_operation_kind_check
        CHECK (operation_kind IN ('invite', 'remove', 'promote', 'demote'));
