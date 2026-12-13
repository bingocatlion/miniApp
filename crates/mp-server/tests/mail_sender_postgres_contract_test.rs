//! Real Notify worker lease, restricted PostgreSQL role, and loopback SMTP recipient.

#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::time::Duration;

use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{Bool, Integer, Text},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::{
    mail_sender::MailSender,
    worker::{Worker, WorkerCtx},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(QueryableByName)]
struct QueueState {
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Bool)]
    has_code: bool,
    #[diesel(sql_type = Integer)]
    attempts: i32,
    #[diesel(sql_type = Bool)]
    scheduled: bool,
}

struct MailFixture {
    owner: PgConnection,
    ctx: WorkerCtx,
    role: String,
    restricted_url: url::Url,
}

/// Provisions the registered mail job and the same role memberships used by the real worker.
fn mail_fixture(expiration_seconds: i32) -> MailFixture {
    let url = pg_test_db::fresh_database_url_with_runner("registration_mail");
    let mut owner = PgConnection::establish(&url).unwrap();
    let role = format!("signup_mail_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'test_signup_mail';
         GRANT mp_platform_app, mp_notify_worker TO {role};
         INSERT INTO mp_platform.worker_lease (name, holder, expires_at, fencing)
         VALUES ('mail_sender', 'mail-test', now() + interval '5 minutes', 1);"
        ))
        .unwrap();
    diesel::sql_query("INSERT INTO mp_notify.mail_queue (to_addr, template, locale, params)
        VALUES ('recipient@example.invalid', 'native_registration_otp', 'zh-CN',
                jsonb_build_object('code', '045123', 'expires_at', now() + $1 * interval '1 second'))")
        .bind::<Integer, _>(expiration_seconds).execute(&mut owner).unwrap();
    let mut restricted_url = url::Url::parse(&url).unwrap();
    restricted_url.set_username(&role).unwrap();
    restricted_url
        .set_password(Some("test_signup_mail"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted_url.as_str()))
        .unwrap();
    let ctx = WorkerCtx {
        pool,
        name: "mail_sender",
        domain: "notify",
        holder: "mail-test".into(),
        fencing: 1,
        cancel: CancellationToken::new(),
    };
    MailFixture {
        owner,
        ctx,
        role,
        restricted_url,
    }
}

impl MailFixture {
    /// Reads the current state independently from the role under test.
    fn state(&mut self) -> QueueState {
        diesel::sql_query(
            "SELECT state, params ? 'code' AS has_code, attempts,
            next_attempt_at > now() AS scheduled FROM mp_notify.mail_queue",
        )
        .get_result(&mut self.owner)
        .unwrap()
    }

    /// Releases the role after its worker has finished using the restricted pool.
    fn close(self) {
        let Self {
            mut owner,
            ctx,
            role,
            ..
        } = self;
        drop(ctx);
        owner.batch_execute(&format!("DROP ROLE {role}")).unwrap();
    }
}

#[tokio::test]
async fn should_deliver_due_registration_mail_and_remove_the_queued_secret_after_smtp_acceptance() {
    // Given an isolated Notify outbox, a leased restricted worker and a loopback SMTP sink.
    let mut fixture = mail_fixture(600);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("smtp://{}", listener.local_addr().unwrap());
    let received =
        tokio::spawn(async move { receive_mail(&listener, b"250 message accepted\r\n").await });
    let worker = MailSender::smtp(&relay, "example.invalid", "development").unwrap();

    // When the due job is picked up and the SMTP server acknowledges the message body.
    assert_eq!(worker.tick(&fixture.ctx).await.unwrap(), 1);
    let (recipient, body) = tokio::time::timeout(Duration::from_secs(5), received)
        .await
        .expect("SMTP receiver was reached")
        .unwrap();

    // Then the SMTP envelope and body match, the receipt is durable, and the OTP is scrubbed.
    assert_eq!(recipient, "recipient@example.invalid");
    assert!(
        body.contains("045123"),
        "delivered body contains the fixture code"
    );
    let state = fixture.state();
    assert_eq!(state.state, "sent");
    assert!(!state.has_code);
    assert_eq!(state.attempts, 1);
    assert_eq!(worker.tick(&fixture.ctx).await.unwrap(), 0);
    fixture.close();
}

#[tokio::test]
async fn should_scrub_expired_mail_without_opening_an_smtp_connection() {
    let mut fixture = mail_fixture(-60);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let worker = MailSender::smtp(
        &format!("smtp://{}", listener.local_addr().unwrap()),
        "example.invalid",
        "development",
    )
    .unwrap();
    assert_eq!(worker.tick(&fixture.ctx).await.unwrap(), 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(150), listener.accept())
            .await
            .is_err()
    );
    let state = fixture.state();
    assert_eq!(state.state, "expired");
    assert!(!state.has_code);
    assert_eq!(state.attempts, 0);
    fixture.close();
}

#[tokio::test]
async fn should_schedule_a_temporary_rejection_then_scrub_a_permanent_rejection_with_the_same_message_id(
) {
    let mut fixture = mail_fixture(600);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let worker = MailSender::smtp(
        &format!("smtp://{}", listener.local_addr().unwrap()),
        "example.invalid",
        "development",
    )
    .unwrap();
    let received = tokio::spawn(async move {
        let first = receive_mail(&listener, b"451 Try later\r\n").await;
        let second = receive_mail(&listener, b"550 Rejected\r\n").await;
        (first.1, second.1)
    });
    assert_eq!(worker.tick(&fixture.ctx).await.unwrap(), 1);
    let pending = fixture.state();
    assert_eq!(pending.state, "pending");
    assert!(pending.has_code && pending.scheduled);
    assert_eq!(pending.attempts, 1);
    assert_eq!(worker.tick(&fixture.ctx).await.unwrap(), 0);
    fixture
        .owner
        .batch_execute("UPDATE mp_notify.mail_queue SET next_attempt_at = now()")
        .unwrap();
    assert_eq!(worker.tick(&fixture.ctx).await.unwrap(), 1);
    let failed = fixture.state();
    assert_eq!(failed.state, "failed");
    assert!(!failed.has_code);
    assert_eq!(failed.attempts, 2);
    let (first, second) = tokio::time::timeout(Duration::from_secs(5), received)
        .await
        .unwrap()
        .unwrap();
    let first_id = first
        .lines()
        .find(|line| line.starts_with("Message-ID:"))
        .expect("SMTP Message-ID");
    assert!(second.lines().any(|line| line == first_id));
    fixture.close();
}

#[tokio::test]
async fn should_select_the_configured_worker_through_the_native_process_role() {
    let mut fixture = mail_fixture(600);
    let storage = tempfile::tempdir().unwrap();
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let locales = storage.path().join("locales");
    std::fs::create_dir(&locales).unwrap();
    for locale in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
        std::fs::copy(project.join("locales").join(locale), locales.join(locale)).unwrap();
    }
    fixture
        .owner
        .batch_execute(
            "DELETE FROM mp_platform.worker_lease WHERE name = 'mail_sender';
            UPDATE mp_notify.mail_queue SET template = 'native_login_otp'",
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("smtp://{}", listener.local_addr().unwrap());
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .current_dir(storage.path())
        .args([
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--workers",
            "1",
        ])
        .env_clear()
        .envs([
            ("RUN_MODE", "development"),
            ("MP_ROLE", "worker"),
            ("DATABASE_URL", fixture.restricted_url.as_str()),
            ("MAIL_TRANSPORT", "smtp"),
            ("SMTP_URL", &relay),
            ("MAIL_FROM_DOMAIN", "example.invalid"),
            ("LOG_FILE_ENABLED", "false"),
            ("STORAGE_BACKEND", "local"),
            ("AUDIT_BACKEND", "none"),
        ])
        .env("CASBIN_MODEL_PATH", project.join("casbin/model.conf"))
        .env("FS_LOCAL_BASE_PATH", storage.path().join("uploads"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let receipt = tokio::time::timeout(
        Duration::from_secs(12),
        receive_mail(&listener, b"250 message accepted\r\n"),
    )
    .await;
    if receipt.is_err() {
        let _ = child.start_kill();
        let output = child.wait_with_output().await.unwrap();
        fixture.close();
        panic!(
            "native worker did not reach local SMTP, exit {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let (recipient, body) = receipt.unwrap();
    assert_eq!(recipient, "recipient@example.invalid");
    assert!(body.contains("045123"));
    assert!(body.contains("Message-ID: <login-otp."));
    tokio::time::timeout(Duration::from_secs(4), async {
        while fixture.state().state != "sent" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    child.kill().await.unwrap();
    assert!(!fixture.state().has_code);
    fixture.close();
}

#[test]
fn should_require_tls_outside_an_unauthenticated_loopback_fixture() {
    for (url, mode) in [
        ("smtp://127.0.0.1:1025", "production"),
        ("smtp://example.invalid:25", "development"),
        ("smtp://user:secret@127.0.0.1:1025", "development"),
        ("smtp://example.invalid:587?tls=opportunistic", "production"),
        (
            "smtp://example.invalid:587?tls=required&tls=opportunistic",
            "production",
        ),
    ] {
        assert!(MailSender::smtp(url, "example.invalid", mode).is_err());
    }
    for url in [
        "smtps://example.invalid:465",
        "smtp://example.invalid:587?tls=required",
    ] {
        assert!(MailSender::smtp(url, "example.invalid", "production").is_ok());
    }
}

/// Accepts one real SMTP message locally and returns the captured envelope recipient and body.
async fn receive_mail(listener: &TcpListener, data_reply: &[u8]) -> (String, String) {
    let (socket, _) = listener.accept().await.unwrap();
    let (read, mut write) = socket.into_split();
    let mut read = BufReader::new(read);
    write
        .write_all(b"220 local-fixture ESMTP\r\n")
        .await
        .unwrap();
    let mut recipient = String::new();
    let mut message = String::new();
    loop {
        let mut line = String::new();
        if read.read_line(&mut line).await.unwrap() == 0 {
            break;
        }
        if line.starts_with("RCPT TO:") {
            recipient = line.trim()["RCPT TO:".len()..]
                .trim_matches(['<', '>'])
                .to_owned();
        }
        if line == "DATA\r\n" {
            write.write_all(b"354 Send data\r\n").await.unwrap();
            loop {
                line.clear();
                assert!(read.read_line(&mut line).await.unwrap() > 0);
                if line == ".\r\n" {
                    break;
                }
                message.push_str(&line);
            }
            write.write_all(data_reply).await.unwrap();
            continue;
        } else if line == "QUIT\r\n" {
            write.write_all(b"221 Bye\r\n").await.unwrap();
            break;
        }
        write.write_all(b"250 OK\r\n").await.unwrap();
    }
    (recipient, message)
}
