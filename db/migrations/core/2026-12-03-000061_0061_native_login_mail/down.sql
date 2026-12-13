DELETE FROM mp_notify.mail_template
    WHERE template = 'native_login_otp' AND locale IN ('zh-CN', 'en-US')
      AND tenant_id = '00000000-0000-0000-0000-000000000000';
CREATE INDEX ix_mail_native_registration_due ON mp_notify.mail_queue (next_attempt_at, id)
    WHERE state = 'pending' AND template = 'native_registration_otp';
DROP INDEX mp_notify.ix_mail_native_email_otp_due;
