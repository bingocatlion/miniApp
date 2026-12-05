//! Instance-scoped native log delivery for the platform SDK.

mod scrub;

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    sync::{mpsc, Arc, LazyLock, Mutex, Weak},
};

use tracing::{field::Visit, subscriber::Interest, Dispatch, Event, Level, Metadata, Subscriber};
use tracing_subscriber::{layer::Context, prelude::*, registry::LookupSpan, Layer};

use crate::{config::LoggingConfig, SdkError, SdkResult};

const QUEUE_CAPACITY: usize = 256;
const MAX_FIELD_BYTES: usize = 4 * 1024;

// With one registered dispatch, tracing caches new callsites against the current
// thread's default. A call first reached on an unlogged thread can then be disabled
// for every instance. Keep an inert dispatch registered without making it a default.
static CALLSITE_FALLBACK: LazyLock<Dispatch> =
    LazyLock::new(|| Dispatch::new(tracing::subscriber::NoSubscriber::default()));

/// Trusted native host callback for sanitized SDK logs, invoked on a delivery worker.
pub trait SdkLogSink: Send + Sync {
    /// Receives one SDK event after level filtering and redaction.
    fn log(&self, level: Level, target: &str, message: &str);
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LogSettings {
    level: Level,
    file_name: Option<PathBuf>,
    json_file: bool,
}

impl LogSettings {
    /// Validates the level and confines optional file logging to the instance's private root.
    pub(crate) fn new(config: &LoggingConfig) -> SdkResult<Self> {
        let level = config
            .level
            .parse()
            .map_err(|_| SdkError::config("invalid SDK log level"))?;
        let file_name = if config.enable_file_logging {
            let name = Path::new(config.log_file_path.as_deref().unwrap_or("sdk.log"));
            let mut components = name.components();
            if !matches!(components.next(), Some(Component::Normal(_)))
                || components.next().is_some()
                || name.file_name() != Some(name.as_os_str())
            {
                return Err(SdkError::config(
                    "SDK log file must be a name within the storage root",
                ));
            }
            Some(name.to_owned())
        } else {
            None
        };
        Ok(Self {
            level,
            file_name,
            json_file: config.enable_file_logging && config.enable_json_format,
        })
    }

    /// Determines whether the builder requested a delivery destination.
    pub(crate) fn enabled(&self, sink: Option<&Arc<dyn SdkLogSink>>) -> bool {
        self.file_name.is_some() || sink.is_some()
    }
}

#[derive(Clone)]
struct LogRecord {
    level: Level,
    target: &'static str,
    instance: uuid::Uuid,
    timestamp: chrono::DateTime<chrono::Utc>,
    message: String,
}

type OutputQueue = Arc<Mutex<Option<mpsc::SyncSender<LogRecord>>>>;

pub(crate) struct NativeLog {
    dispatch: Dispatch,
    instance: uuid::Uuid,
    settings: LogSettings,
    sink: Option<Weak<dyn SdkLogSink>>,
    queue: OutputQueue,
}

impl NativeLog {
    /// Starts asynchronous delivery and leaves the destination unopened until its first event.
    pub(crate) fn start(
        settings: LogSettings,
        sink: Option<Arc<dyn SdkLogSink>>,
        root: &Path,
    ) -> SdkResult<Option<Self>> {
        if !settings.enabled(sink.as_ref()) {
            return Ok(None);
        }
        LazyLock::force(&CALLSITE_FALLBACK);
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let queue = Arc::new(Mutex::new(Some(sender)));
        let instance = uuid::Uuid::now_v7();
        let dispatch = Dispatch::new(tracing_subscriber::registry().with(LogLayer {
            queue: queue.clone(),
            level: settings.level,
            instance,
        }));
        let destination = settings.file_name.as_ref().map(|name| root.join(name));
        let json_file = settings.json_file;
        let callback_identity = sink.as_ref().map(Arc::downgrade);
        std::thread::Builder::new()
            .name("mp-sdk-log".into())
            .spawn(move || deliver(receiver, sink, destination, json_file))
            .map_err(|_| SdkError::config("could not start SDK log delivery"))?;
        Ok(Some(Self {
            dispatch,
            instance,
            settings,
            sink: callback_identity,
            queue,
        }))
    }

    /// Checks whether a second builder can reuse the active log configuration.
    pub(crate) fn matches(
        &self,
        settings: &LogSettings,
        sink: Option<&Arc<dyn SdkLogSink>>,
    ) -> bool {
        self.settings == *settings
            && match (&self.sink, sink) {
                (None, None) => true,
                (Some(current), Some(requested)) => current.ptr_eq(&Arc::downgrade(requested)),
                _ => false,
            }
    }

    /// Copies the dispatch for a native runtime or a scoped host operation.
    pub(crate) fn dispatch(&self) -> Dispatch {
        self.dispatch.clone()
    }

    /// Enqueues a static lifecycle event even when the owning runtime has already stopped.
    pub(crate) fn lifecycle(
        &self,
        level: Level,
        target: &'static str,
        message: &'static str,
        success: Option<bool>,
    ) {
        if level <= self.settings.level {
            let message = match success {
                Some(value) => format!("{message} success={value}"),
                None => message.to_owned(),
            };
            enqueue(
                &self.queue,
                LogRecord {
                    level,
                    target,
                    instance: self.instance,
                    timestamp: crate::time::utc_now(),
                    message,
                },
            );
        }
    }

    /// Stops admission and lets the delivery worker drain queued events independently.
    pub(crate) fn close(&self) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.take();
        }
    }
}

impl Drop for NativeLog {
    /// Releases the delivery worker even if a host still holds a dispatch clone.
    fn drop(&mut self) {
        self.close();
    }
}

struct LogLayer {
    queue: OutputQueue,
    level: Level,
    instance: uuid::Uuid,
}

#[derive(Clone)]
struct AppId(String);

impl<S: Subscriber + for<'lookup> LookupSpan<'lookup>> Layer<S> for LogLayer {
    /// Matches SDK callsites without caching a per-instance level decision process-wide.
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if sdk_target(metadata.target()) {
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    /// Restricts collection to SDK code and applies the instance's log level.
    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        sdk_target(metadata.target())
            && if metadata.is_span() {
                metadata.name() == "sdk_application"
            } else {
                *metadata.level() <= self.level
            }
    }

    /// Retains a validated application tag for events within that application's operation.
    fn on_new_span(
        &self,
        attributes: &tracing::span::Attributes<'_>,
        id: &tracing::Id,
        context: Context<'_, S>,
    ) {
        let mut fields = Fields::default();
        attributes.record(&mut fields);
        if let (Some(app), Some(span)) = (fields.app, context.span(id)) {
            span.extensions_mut().insert(app);
        }
    }

    /// Sanitizes the event before sending to the bounded queue without waiting for delivery.
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let metadata = event.metadata();
        let mut fields = Fields {
            keep_message: *metadata.level() != Level::ERROR,
            ..Default::default()
        };
        event.record(&mut fields);
        let app = fields.app.or_else(|| {
            context.event_scope(event).and_then(|mut scope| {
                scope.find_map(|span| span.extensions().get::<AppId>().cloned())
            })
        });
        let mut output = fields.message.unwrap_or_else(|| {
            if fields.keep_message {
                "SDK event"
            } else {
                "SDK error"
            }
            .into()
        });
        if let Some(AppId(app)) = app {
            output.push_str(&format!(" app_id={app}"));
        }
        for (key, value) in fields.labels {
            output.push_str(&format!(" {key}={value}"));
        }
        enqueue(
            &self.queue,
            LogRecord {
                level: *metadata.level(),
                target: metadata.target(),
                instance: self.instance,
                timestamp: crate::time::utc_now(),
                message: output,
            },
        );
    }
}

/// Admits an already sanitized event without waiting on the delivery worker.
fn enqueue(queue: &OutputQueue, record: LogRecord) {
    if let Ok(queue) = queue.lock() {
        if let Some(sender) = queue.as_ref() {
            let _ = sender.try_send(record);
        }
    }
}

/// Keeps application and dependency diagnostics out of the SDK's native stream.
fn sdk_target(target: &str) -> bool {
    target == "mp_sdk_core"
        || target == "mp_sdk_ffi"
        || target.starts_with("mp_sdk_core::")
        || target.starts_with("mp_sdk_ffi::")
}

#[derive(Default)]
struct Fields {
    keep_message: bool,
    message: Option<String>,
    app: Option<AppId>,
    labels: Vec<(&'static str, String)>,
}

/// Recognizes the fields meant for operational diagnostics, excluding request and error bodies.
fn visible(name: &str) -> bool {
    matches!(
        name,
        "message"
            | "app_id"
            | "method"
            | "status"
            | "code"
            | "error_key"
            | "request_id"
            | "epoch"
            | "success"
            | "retryable"
            | "count"
            | "bytes"
            | "attempt"
    )
}

impl Visit for Fields {
    /// Collects only known fields, preserving typed numeric data without retaining the raw error.
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if visible(field.name()) && (field.name() != "message" || self.keep_message) {
            let mut bounded = BoundedText::default();
            use std::fmt::Write as _;
            if write!(bounded, "{value:?}").is_ok() {
                self.record_str(field, &bounded.0);
            }
        }
    }

    /// Normalizes strings and copies only canonical public mini-app identifiers.
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        let name = field.name();
        if !visible(name)
            || value.len() > MAX_FIELD_BYTES
            || (name == "message" && !self.keep_message)
        {
            return;
        }
        if name == "app_id" {
            if mp_kernel::ids::PublicIdKind::MiniApp
                .decode(value)
                .is_some()
            {
                self.app = Some(AppId(value.to_owned()));
            }
        } else if name == "message" {
            self.message = Some(scrub::sanitize(value));
        } else {
            self.labels.push((name, scrub::sanitize(value)));
        }
    }
}

#[derive(Default)]
struct BoundedText(String);

impl std::fmt::Write for BoundedText {
    /// Refuses a field that cannot be inspected and scrubbed as a whole.
    fn write_str(&mut self, value: &str) -> std::fmt::Result {
        if value.len() > MAX_FIELD_BYTES - self.0.len() {
            return Err(std::fmt::Error);
        }
        self.0.push_str(value);
        Ok(())
    }
}

/// Writes accepted events and calls the host in sequence on the delivery worker.
fn deliver(
    receiver: mpsc::Receiver<LogRecord>,
    sink: Option<Arc<dyn SdkLogSink>>,
    mut destination: Option<PathBuf>,
    json: bool,
) {
    let mut file = None;
    for record in receiver {
        if let Some(path) = destination.take() {
            match open_file(&path) {
                Ok(opened) => file = Some(opened),
                Err(_) => report_file_error(sink.as_deref()),
            }
        }
        if let Some(log) = &mut file {
            let mut line = if json {
                serde_json::json!({"timestamp": record.timestamp, "instance": record.instance, "level": record.level.as_str(), "target": record.target, "message": record.message}).to_string()
            } else {
                format!(
                    "{} {} {} {} {}",
                    record.timestamp.to_rfc3339(),
                    record.instance,
                    record.level,
                    record.target,
                    record.message
                )
            };
            // Append each complete record together if a previous instance is still draining.
            line.push('\n');
            if log.write_all(line.as_bytes()).is_err() {
                file = None;
                report_file_error(sink.as_deref());
            }
        }
        if let Some(sink) = &sink {
            sink.log(record.level, record.target, &record.message);
        }
    }
}

/// Opens an append-only regular file under the private root, without following a file symlink.
fn open_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Ok(metadata) = path.symlink_metadata() {
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid SDK log destination",
            ));
        }
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SDK log destination",
        ));
    }
    Ok(file)
}

/// Reports file delivery failure without exposing the host's filesystem path.
fn report_file_error(sink: Option<&dyn SdkLogSink>) {
    const MESSAGE: &str = "SDK log file unavailable";
    if let Some(sink) = sink {
        sink.log(Level::ERROR, "mp_sdk_core::logging", MESSAGE);
    } else {
        tracing::error!("{MESSAGE}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RuntimeHolder;
    use tokio::sync::mpsc as async_mpsc;

    struct Collector(async_mpsc::UnboundedSender<(Level, String)>);

    impl SdkLogSink for Collector {
        /// Forwards the same sanitized message observed by a native host callback.
        fn log(&self, level: Level, _: &str, message: &str) {
            let _ = self.0.send((level, message.into()));
        }
    }

    /// Instance-owned workers deliver only their own events and never write the fixture secrets.
    #[tokio::test]
    async fn should_route_redacted_events_to_the_instance_sink_and_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("instance.jsonl");
        let (left, mut left_events) = async_mpsc::unbounded_channel();
        let (right, mut right_events) = async_mpsc::unbounded_channel();
        let verbose = LogSettings::new(&LoggingConfig {
            level: "debug".into(),
            enable_file_logging: true,
            enable_json_format: true,
            log_file_path: Some("instance.jsonl".into()),
        })
        .unwrap();
        let warnings = LogSettings::new(&LoggingConfig {
            level: "warn".into(),
            ..Default::default()
        })
        .unwrap();
        let left = NativeLog::start(verbose, Some(Arc::new(Collector(left))), temp.path())
            .unwrap()
            .unwrap();
        let right = NativeLog::start(warnings, Some(Arc::new(Collector(right))), temp.path())
            .unwrap()
            .unwrap();
        let a = RuntimeHolder::with_log_dispatch(None, Some(left.dispatch())).unwrap();
        let b = RuntimeHolder::with_log_dispatch(None, Some(right.dispatch())).unwrap();
        let private = [
            "mprt_refresh_fixture",
            "mpdv_device_fixture",
            "fixtureAccessSecret",
            "pkce_seed_fixture",
            "sigfixture",
            "alice@fixture.invalid",
            "415) 555-0199",
            "Private Store",
            "raw_application_error",
        ];
        let fixture = "left fixture mprt_refresh_fixture mpdv_device_fixture Authorization: Bearer fixtureAccessSecret code_verifier=pkce_seed_fixture sign=sigfixture alice@fixture.invalid +1 (415) 555-0199 path=\"/Users/fixture/Private Store/cache.db\"";

        let (first, second) = tokio::join!(
            a.handle().spawn(async move {
                tracing::debug!(error = "raw_application_error", code = 3411, "{fixture}");
            }),
            b.handle().spawn(async {
                tracing::debug!("right below threshold");
                tracing::warn!("right fixture");
            })
        );
        first.unwrap();
        second.unwrap();
        let (left_event, right_event) =
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                (
                    left_events.recv().await.unwrap(),
                    right_events.recv().await.unwrap(),
                )
            })
            .await
            .unwrap();
        assert_eq!(left_event.0, Level::DEBUG);
        assert_eq!(right_event, (Level::WARN, "right fixture".into()));
        assert!(left_event.1.starts_with("left fixture"));
        assert!(left_event.1.contains("code=3411"));
        assert!(left_event.1.contains("difile://…"));
        let recorded: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(recorded["message"], left_event.1);
        assert_eq!(recorded["level"], "DEBUG");
        for secret in private {
            assert!(
                !left_event.1.contains(secret),
                "private fixture reached the log: {secret}"
            );
        }
        assert!(left_events.try_recv().is_err());
        assert!(right_events.try_recv().is_err());
        left.close();
        right.close();
    }

    /// A borrowed executor keeps the SDK app tag scoped to one operation.
    #[cfg(feature = "updates")]
    #[tokio::test]
    async fn should_scope_a_borrowed_runtime_log_to_its_application() {
        let directory = tempfile::tempdir().unwrap();
        let key = mp_kernel::host_key::GeneratedHostKey::generate().unwrap();
        let app = mp_kernel::ids::PublicIdKind::MiniApp.encode(91);
        let (send, mut received) = async_mpsc::unbounded_channel();
        let sdk = crate::MpSdkBuilder::new(crate::MpConfig {
            host_key: key.host_key,
            host_secret: key.secret,
            base_url: "http://127.0.0.1:1".into(),
            storage_root: directory.path().join("sdk"),
        })
        .runtime(tokio::runtime::Handle::current())
        .log_sink(Arc::new(Collector(send)))
        .build()
        .await
        .unwrap();
        assert!(received.recv().await.unwrap().1.starts_with("initialized"));
        sdk.trace_app(&app, async {
            tracing::info!("borrowed application");
        })
        .await;
        tracing::info!("host operation outside the scoped future");
        let (_, message) = tokio::time::timeout(std::time::Duration::from_secs(3), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(message, format!("borrowed application app_id={app}"));
        sdk.shutdown().await.unwrap();
        let (_, stopped) = tokio::time::timeout(std::time::Duration::from_secs(3), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(stopped.starts_with("published SDK foundation shutdown result"));
        assert!(!directory.path().join("sdk").exists());
    }

    /// An enabled file sink never follows a symlink to another file.
    #[cfg(unix)]
    #[test]
    fn should_reject_a_symlink_as_the_file_destination() {
        let directory = tempfile::tempdir().unwrap();
        let protected = directory.path().join("protected.txt");
        std::fs::write(&protected, "fixture").unwrap();
        let destination = directory.path().join("sdk.log");
        std::os::unix::fs::symlink(&protected, &destination).unwrap();
        assert!(open_file(&destination).is_err());
        assert_eq!(std::fs::read_to_string(protected).unwrap(), "fixture");
    }
}
