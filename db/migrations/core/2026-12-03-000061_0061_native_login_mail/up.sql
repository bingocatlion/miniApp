-- The Notify worker selects both native email OTP purposes on the same lease.
CREATE INDEX ix_mail_native_email_otp_due ON mp_notify.mail_queue (next_attempt_at, id)
    WHERE state = 'pending' AND template IN ('native_registration_otp', 'native_login_otp');
DROP INDEX mp_notify.ix_mail_native_registration_due;

INSERT INTO mp_notify.mail_template (template, locale, subject, body) VALUES
    ('native_login_otp', 'zh-CN', 'Web IM 登录验证码', E'登录验证码：{{code}}\n\n若非本人操作，请忽略此邮件。'),
    ('native_login_otp', 'en-US', 'Your Web IM sign-in code', E'Sign-in code: {{code}}\n\nIf you did not request this code, ignore this email.')
ON CONFLICT (template, locale, tenant_id) DO NOTHING;
