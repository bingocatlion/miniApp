ALTER TABLE ab_im.im_dialogs
    ADD COLUMN pinned_order integer CHECK (pinned_order > 0);

CREATE UNIQUE INDEX uq_im_dialogs_owner_pinned_order
    ON ab_im.im_dialogs (tenant_id, app_id, user_id, pinned_order)
    WHERE pinned_order IS NOT NULL;
