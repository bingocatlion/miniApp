CREATE INDEX ix_p2p_call_states_expiry
    ON ab_im.p2p_call_states (updated_at, app_id, call_id);
