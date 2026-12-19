DELETE FROM mp_notify.mail_template
    WHERE template = 'native_registration_otp' AND locale IN ('zh-CN', 'en-US')
      AND tenant_id = '00000000-0000-0000-0000-000000000000';
DROP INDEX IF EXISTS mp_notify.ix_mail_native_registration_due;
