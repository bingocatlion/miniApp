//! Native platform video task contracts using a controllable codec callback.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

use diesel::{sql_types::Text, RunQueryDsl};
use mp_sdk_ffi::{
    AppVideoTask, BridgeCallError, CompressVideoOptions, EventListener, MediaClient,
    MediaTaskStatus, MpSdk, PlatformMediaProcessor, SdkError, TranscodeVideoOptions,
    VideoContainer, VideoQuality,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};

use super::{
    virtual_files::{open_host, Resolver, PREFIX},
    NativeAccountStack,
};

const SOURCE: &[u8] = b"\0\0\0\x18ftypisom\0\0\0\0isommp42";
const ENCODED: &[u8] = b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom";
type EncoderGate = Arc<(Mutex<bool>, Condvar)>;

#[derive(Default)]
struct CodecFixture {
    waiting: Mutex<HashMap<String, EncoderGate>>,
    started: Notify,
    requests: Mutex<Vec<Value>>,
}

impl PlatformMediaProcessor for CodecFixture {
    /// Describes the nominal fixture codec capability without opening platform devices.
    fn probe_capabilities_json(&self) -> Result<String, SdkError> {
        Ok(json!({"video_codec":"h264"}).to_string())
    }

    /// Exercises correct, copied and late-result branches of the existing processor contract.
    fn process_video_upload_json(&self, request: String) -> Result<String, SdkError> {
        let request: Value = serde_json::from_str(&request).unwrap();
        let id = request["task_id"].as_str().unwrap();
        let source = Path::new(request["input_local_path"].as_str().unwrap());
        let output = request["output_video_path"].as_str().unwrap();
        let cover = request["output_cover_path"].as_str().unwrap();
        self.requests.lock().unwrap().push(request.clone());
        if source.ends_with("held.mp4") {
            let gate = Arc::new((Mutex::new(false), Condvar::new()));
            self.waiting.lock().unwrap().insert(id.into(), gate.clone());
            self.started.notify_one();
            let (cancelled, _) = gate
                .1
                .wait_timeout_while(
                    gate.0.lock().unwrap(),
                    Duration::from_secs(15),
                    |cancelled| !*cancelled,
                )
                .unwrap();
            assert!(*cancelled, "the codec never received cancellation");
            self.waiting.lock().unwrap().remove(id);
        }
        let content = if source.ends_with("copy.mp4") {
            SOURCE
        } else {
            ENCODED
        };
        std::fs::write(output, content).unwrap();
        std::fs::write(cover, b"auxiliary fixture").unwrap();
        let video_codec = if source.ends_with("wrong-codec.mp4") {
            "h264"
        } else {
            request["transcode_options"]["video_codec"]
                .as_str()
                .unwrap()
        };
        let audio_codec = if source.ends_with("wrong-audio.mp4") {
            Some("opus")
        } else if source.ends_with("silent.mp4") {
            None
        } else {
            Some("aac")
        };
        let video_receipt = json!({"video_codec":video_codec, "audio_codec":audio_codec});
        Ok(
            json!({"engine":"fixture", "output_video_path":output, "output_cover_path":cover, "video_result_json":video_receipt.to_string()})
                .to_string(),
        )
    }

    /// Releases a held codec worker. It still returns a late output to test SDK cleanup.
    fn cancel_media_task(&self, task_id: String) -> Result<(), SdkError> {
        let gate = self.waiting.lock().unwrap().get(&task_id).cloned();
        if let Some(gate) = gate {
            *gate.0.lock().unwrap() = true;
            gate.1.notify_one();
        }
        Ok(())
    }
}

/// Creates one application video input reference with explicitly testable processor settings.
fn options(filename: &str) -> CompressVideoOptions {
    CompressVideoOptions {
        path: format!("{PREFIX}usr/{filename}"),
        quality: Some(VideoQuality::Low),
        bitrate_kbps: Some(1400),
        max_resolution: Some(480),
    }
}

/// Waits on a bounded interval for a native job to reach a terminal snapshot.
pub(super) async fn terminal(client: &MediaClient, id: &str) -> AppVideoTask {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let task = client.video_task(id.into()).unwrap();
            if !matches!(
                task.status,
                MediaTaskStatus::Pending | MediaTaskStatus::Running
            ) {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

/// Waits for every aborted encoder directory to be deleted while retaining a successful result.
async fn await_cleanup(temporary: PathBuf) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while std::fs::read_dir(&temporary).unwrap().count() != 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// Checks video submission, isolation, successful output, cancellation and late-result cleanup.
#[actix_web::test]
async fn should_scope_video_encoder_jobs_to_the_bound_launch() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"media\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    let codec = Arc::new(CodecFixture::default());
    let paths = Resolver::new(&stack);
    let root = paths.parent.join(&stack.app_ref);
    std::fs::create_dir_all(root.join("usr")).unwrap();
    for name in ["source.mp4", "copy.mp4", "held.mp4"] {
        std::fs::write(root.join("usr").join(name), SOURCE).unwrap();
    }
    let (sdk, app) = open_host(&mut stack, paths, Some(codec.clone())).await;
    let media = app.media().unwrap();
    let queued = media.compress_video(options("source.mp4")).await.unwrap();
    assert_eq!(queued.status, MediaTaskStatus::Pending);
    let done = terminal(&media, &queued.task_id).await;
    assert_eq!(done.status, MediaTaskStatus::Completed);
    assert_eq!(done.progress, 100);
    let output = done.output_path.unwrap();
    assert!(output.starts_with(&format!("{PREFIX}tmp/mp-video-")));
    let file = PathBuf::from(app.resolve_virtual_path(output).await.unwrap());
    assert_eq!(std::fs::read(&file).unwrap(), ENCODED);
    assert_eq!(
        std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
        1
    );
    assert_eq!(std::fs::read(root.join("usr/source.mp4")).unwrap(), SOURCE);
    let last = codec.requests.lock().unwrap()[0].clone();
    assert_eq!(last["task_id"], queued.task_id);
    assert_eq!(last["transcode_options"]["target_bitrate"], 1_400_000);
    assert_eq!(last["transcode_options"]["resolution_preset"], "480p");
    assert_eq!(
        last["transcode_options"]["keep_original_when_smaller"],
        false
    );
    assert_eq!(
        media
            .cancel_video_task(queued.task_id.clone())
            .unwrap()
            .status,
        MediaTaskStatus::Completed
    );

    let other_ticket = sdk
        .prepare_launch(stack.app_ref.clone())
        .await
        .unwrap()
        .ticket
        .unwrap();
    let other = sdk
        .bind_native_app(stack.app_ref.clone(), other_ticket.clone())
        .await
        .unwrap()
        .media()
        .unwrap();
    assert_eq!(
        other.video_task(queued.task_id).unwrap_err().failure().code,
        1002
    );
    let copy = media.compress_video(options("copy.mp4")).await.unwrap();
    let failed = terminal(&media, &copy.task_id).await;
    assert_eq!(failed.status, MediaTaskStatus::Failed);
    assert_eq!(failed.error_code, Some(9016));
    assert_eq!(failed.output_path, None);

    let held = media.compress_video(options("held.mp4")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), codec.started.notified())
        .await
        .unwrap();
    assert_eq!(
        media.video_task(held.task_id.clone()).unwrap().status,
        MediaTaskStatus::Running
    );
    let cancelled = media.cancel_video_task(held.task_id.clone()).unwrap();
    assert_eq!(cancelled.status, MediaTaskStatus::Cancelled);
    assert_eq!(cancelled.error_code, Some(9003));
    await_cleanup(root.join("tmp")).await;
    assert_eq!(media.video_task(held.task_id).unwrap().output_path, None);

    let held = other.compress_video(options("held.mp4")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), codec.started.notified())
        .await
        .unwrap();
    sdk.close_launch_ticket(other_ticket, stack.app_ref.clone())
        .unwrap();
    assert_eq!(
        other.video_task(held.task_id).unwrap_err().failure().code,
        1302
    );
    await_cleanup(root.join("tmp")).await;
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

struct MediaEvents(mpsc::UnboundedSender<Value>);

impl EventListener for MediaEvents {
    /// Captures JSON packets from the native bridge callback.
    fn on_event(&self, event_json: String) {
        let _ = self.0.send(serde_json::from_str(&event_json).unwrap());
    }
}

/// Invokes one media operation with the same flattened envelope as the mini-program client.
pub(super) async fn invoke_media(
    sdk: &MpSdk,
    app: &str,
    ticket: &str,
    event: &str,
    mut args: Value,
) -> Result<Value, Value> {
    args["__mp"] = json!({"appId":app, "ticket":ticket, "v":1, "rid":uuid::Uuid::now_v7()});
    match sdk
        .bridge_invoke_with_details(
            "MPMedia".into(),
            format!("MPMedia.{event}"),
            args.to_string(),
            Some(app.into()),
        )
        .await
    {
        Ok(value) => Ok(serde_json::from_str(&value).unwrap()),
        Err(BridgeCallError::Rejected { failure_json }) => {
            Err(serde_json::from_str(&failure_json).unwrap())
        }
        Err(error) => panic!("bridge runtime failed: {error}"),
    }
}

/// Bounds each callback assertion without relying on a polling race.
async fn next_media_event(receiver: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .expect("media response timed out")
        .expect("media callback closed")
}

/// Verifies multiple task watches on one physical stream and closes a live synchronous encoder.
#[actix_web::test]
async fn should_stream_native_video_tasks_through_the_miniapp_bridge() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"media\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    let codec = Arc::new(CodecFixture::default());
    let paths = Resolver::new(&stack);
    let app_id = stack.app_ref.clone();
    let root = paths.parent.join(&app_id);
    std::fs::create_dir_all(root.join("usr")).unwrap();
    for name in ["source.mp4", "copy.mp4", "held.mp4"] {
        std::fs::write(root.join("usr").join(name), SOURCE).unwrap();
    }
    let (sdk, _) = open_host(&mut stack, paths, Some(codec.clone())).await;
    let launch = sdk.prepare_launch(app_id.clone()).await.unwrap();
    let ticket = launch.ticket.unwrap();
    let app = sdk
        .bind_native_app(app_id.clone(), ticket.clone())
        .await
        .unwrap();
    let media = app.media().unwrap();
    let call = |event, args| invoke_media(&sdk, &app_id, &ticket, event, args);

    let encoded = call(
        "compressVideo",
        json!({"path":format!("{PREFIX}usr/source.mp4")}),
    )
    .await
    .unwrap();
    let encoded_id = encoded["task_id"].as_str().unwrap();
    let finished = terminal(&media, encoded_id).await;
    assert_eq!(finished.status, MediaTaskStatus::Completed);
    let completed = call("watch", json!({"task_id":encoded_id})).await.unwrap();

    let held = call(
        "compressVideo",
        json!({"path":format!("{PREFIX}usr/held.mp4")}),
    )
    .await
    .unwrap();
    let held_id = held["task_id"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(5), codec.started.notified())
        .await
        .unwrap();
    let active = call("watch", json!({"task_id":held_id})).await.unwrap();
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let subscription = sdk
        .bridge_subscribe_with_details(
            "MPMedia".into(),
            ticket.clone(),
            Arc::new(MediaEvents(sender)),
            Some(app_id.clone()),
        )
        .unwrap();

    let event = next_media_event(&mut receiver).await;
    assert_eq!(event["sub"], completed["sub"]);
    assert_eq!(event["seq"], 1);
    assert_eq!(event["payload"]["kind"], "task");
    assert_eq!(event["payload"]["task_id"], encoded_id);
    assert_eq!(event["payload"]["status"], "completed");
    assert_eq!(event["payload"]["progress"], 100);
    assert_eq!(
        event["payload"]["output_path"],
        finished.output_path.unwrap()
    );
    let event = next_media_event(&mut receiver).await;
    assert_eq!(event["sub"], active["sub"]);
    assert_eq!(event["seq"], 1);
    assert_eq!(event["payload"]["task_id"], held_id);
    assert_eq!(event["payload"]["status"], "running");

    let other = sdk
        .prepare_launch(app_id.clone())
        .await
        .unwrap()
        .ticket
        .unwrap();
    let other_app = sdk
        .bind_native_app(app_id.clone(), other.clone())
        .await
        .unwrap();
    let other_call = |event, args| invoke_media(&sdk, &app_id, &other, event, args);
    for operation in ["getTask", "cancelTask"] {
        let denial = other_call(operation, json!({"task_id":held_id}))
            .await
            .unwrap_err();
        assert_eq!(denial["code"], 1002);
    }
    other_call("watch", json!({"task_id":held_id}))
        .await
        .unwrap();
    let other_owned = other_call(
        "compressVideo",
        json!({"path":format!("{PREFIX}usr/copy.mp4")}),
    )
    .await
    .unwrap();
    let other_owned_id = other_owned["task_id"].as_str().unwrap();
    let other_media = other_app.media().unwrap();
    assert_eq!(
        terminal(&other_media, other_owned_id).await.status,
        MediaTaskStatus::Failed
    );
    let other_watch = other_call("watch", json!({"task_id":other_owned_id}))
        .await
        .unwrap();
    let (sender, mut other_events) = mpsc::unbounded_channel();
    let other_subscription = sdk
        .bridge_subscribe_with_details(
            "MPMedia".into(),
            other.clone(),
            Arc::new(MediaEvents(sender)),
            Some(app_id.clone()),
        )
        .unwrap();
    let other_event = next_media_event(&mut other_events).await;
    assert_eq!(other_event["sub"], other_watch["sub"]);
    assert_eq!(other_event["payload"]["task_id"], other_owned_id);
    drop(other_subscription);
    let cancelled = call("cancelTask", json!({"task_id":held_id}))
        .await
        .unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    let event = next_media_event(&mut receiver).await;
    assert_eq!(event["sub"], active["sub"]);
    assert_eq!(event["seq"], 2);
    assert_eq!(event["payload"]["status"], "cancelled");
    assert_eq!(event["payload"]["error_code"], 9003);
    assert_eq!(
        call("getTask", json!({"task_id":held_id})).await.unwrap(),
        cancelled
    );
    call("unwatch", json!({"sub":active["sub"]})).await.unwrap();

    let failed_id = call(
        "compressVideo",
        json!({"path":format!("{PREFIX}usr/copy.mp4")}),
    )
    .await
    .unwrap()["task_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        terminal(&media, &failed_id).await.status,
        MediaTaskStatus::Failed
    );
    let failed = call("watch", json!({"task_id":failed_id})).await.unwrap();
    let event = next_media_event(&mut receiver).await;
    assert_eq!(event["sub"], failed["sub"]);
    assert_eq!(event["payload"]["status"], "failed");
    assert_eq!(event["payload"]["error"]["code"], 9016);
    assert_eq!(
        call("getTask", json!({"task_id":failed_id})).await.unwrap()["error"],
        event["payload"]["error"]
    );
    assert!(!event.to_string().contains(root.to_str().unwrap()));
    call("unwatch", json!({"sub":failed["sub"]})).await.unwrap();

    let closing = call(
        "compressVideo",
        json!({"path":format!("{PREFIX}usr/held.mp4")}),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), codec.started.notified())
        .await
        .unwrap();
    let closing = call("watch", json!({"task_id":closing["task_id"]}))
        .await
        .unwrap();
    assert_eq!(next_media_event(&mut receiver).await["sub"], closing["sub"]);
    sdk.close_launch_ticket(ticket.clone(), app_id.clone())
        .unwrap();
    let first = next_media_event(&mut receiver).await;
    let second = next_media_event(&mut receiver).await;
    assert_eq!(first["type"], "end");
    assert_eq!(second["type"], "end");
    let ends = [first["sub"].clone(), second["sub"].clone()];
    assert!(ends.contains(&completed["sub"]) && ends.contains(&closing["sub"]));
    await_cleanup(root.join("tmp")).await;
    drop(subscription);
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Requires a transcode receipt for the requested streams before publishing a sandbox output.
#[actix_web::test]
async fn should_enforce_video_transcode_codecs_through_the_miniapp_bridge() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"media\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    let codec = Arc::new(CodecFixture::default());
    let paths = Resolver::new(&stack);
    let app_id = stack.app_ref.clone();
    let root = paths.parent.join(&app_id);
    std::fs::create_dir_all(root.join("usr")).unwrap();
    for name in [
        "source.mp4",
        "wrong-codec.mp4",
        "held.mp4",
        "wrong-audio.mp4",
        "silent.mp4",
    ] {
        std::fs::write(root.join("usr").join(name), SOURCE).unwrap();
    }
    let (sdk, _) = open_host(&mut stack, paths, Some(codec.clone())).await;
    let ticket = sdk
        .prepare_launch(app_id.clone())
        .await
        .unwrap()
        .ticket
        .unwrap();
    let app = sdk
        .bind_native_app(app_id.clone(), ticket.clone())
        .await
        .unwrap();
    let media = app.media().unwrap();
    let call = |event, args| invoke_media(&sdk, &app_id, &ticket, event, args);
    let input = |name: &str| json!({"path":format!("{PREFIX}usr/{name}"), "container":"mp4", "video_codec":"hevc", "audio_codec":"aac"});

    let success = call("transcode", input("source.mp4")).await.unwrap();
    let success = terminal(&media, success["task_id"].as_str().unwrap()).await;
    assert_eq!(success.status, MediaTaskStatus::Completed);
    let destination = app
        .resolve_virtual_path(success.output_path.unwrap())
        .await
        .unwrap();
    assert_eq!(std::fs::read(destination).unwrap(), ENCODED);
    let request = codec.requests.lock().unwrap()[0].clone();
    assert_eq!(request["operation"], "transcode");
    assert_eq!(request["transcode_options"]["video_codec"], "hevc");
    assert_eq!(request["transcode_options"]["audio_codec"], "aac");
    assert_eq!(request["transcode_options"]["container"], "mp4");
    assert_eq!(
        request["transcode_options"]["keep_original_when_smaller"],
        false
    );

    for filename in ["wrong-codec.mp4", "wrong-audio.mp4"] {
        let failure = call("transcode", input(filename)).await.unwrap();
        let failure = terminal(&media, failure["task_id"].as_str().unwrap()).await;
        assert_eq!(failure.status, MediaTaskStatus::Failed);
        assert_eq!(failure.error_code, Some(9016));
        assert_eq!(failure.output_path, None);
    }

    let mut invalid = input("source.mp4");
    invalid["audio_codec"] = json!("opus");
    assert_eq!(call("transcode", invalid).await.unwrap_err()["code"], 1001);
    let mut invalid = input("source.mp4");
    invalid["container"] = json!("mkv");
    assert_eq!(call("transcode", invalid).await.unwrap_err()["code"], 1001);
    assert_eq!(codec.requests.lock().unwrap().len(), 3);

    let held = call("transcode", input("held.mp4")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), codec.started.notified())
        .await
        .unwrap();
    assert_eq!(
        call("cancelTask", held).await.unwrap()["status"],
        "cancelled"
    );
    await_cleanup(root.join("tmp")).await;
    let silent = media
        .transcode_video(TranscodeVideoOptions {
            path: format!("{PREFIX}usr/silent.mp4"),
            container: VideoContainer::Mp4,
            video_codec: None,
            audio_codec: None,
        })
        .await
        .unwrap();
    assert_eq!(
        terminal(&media, &silent.task_id).await.status,
        MediaTaskStatus::Completed
    );
    let last_request = codec.requests.lock().unwrap().last().unwrap().clone();
    assert_eq!(last_request["transcode_options"]["video_codec"], "h264");
    assert_eq!(last_request["transcode_options"]["audio_codec"], "aac");
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}
