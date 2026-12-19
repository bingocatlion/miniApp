-- Registration OTPs have a short delivery deadline and do not share batching with other templates.
CREATE INDEX IF NOT EXISTS ix_mail_native_registration_due
    ON mp_notify.mail_queue (next_attempt_at, id)
    WHERE state = 'pending' AND template = 'native_registration_otp';

INSERT INTO mp_notify.mail_template (template, locale, subject, body) VALUES
    ('native_registration_otp', 'zh-CN', 'Web IM 注册验证码', E'验证码：{{code}}\n\n请尽快使用。若验证码已失效，请在注册页重新获取。'),
    ('native_registration_otp', 'en-US', 'Your Web IM registration code', E'Verification code: {{code}}\n\nUse it soon. If the code expires, request a new one from the registration page.')
ON CONFLICT (template, locale, tenant_id) DO NOTHING;
