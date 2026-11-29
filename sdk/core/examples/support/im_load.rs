//! Authenticated Wire2 connection and message latency sampling for the IM load gate.

use std::{collections::HashSet, sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use futures::{stream, StreamExt, TryStreamExt};
use im_protocol::{client::ConnectionState, wire2::SessionHandle};
use mp_sdk_core::im::{
    adapter::ProtocolClientRuntime,
    credentials::ImCredentialProvider,
    group::{ProtocolClientRpcTransport, SessionRpcTransport},
};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use tokio_util::task::LocalPoolHandle;

use super::native::{read_input, stage_error, DeliveryProbe, DeviceInput, SeedDevice};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoadInput {
    auth_origin: String,
    wire_app_ref: String,
    devices: Vec<DeviceInput>,
    hold_seconds: u64,
    sample_count: usize,
    ramp_parallelism: usize,
}

impl LoadInput {
    /// Checks fixture bounds and session uniqueness before sending requests.
    fn validate(&self) -> Result<()> {
        ensure!(
            (2..=10_000).contains(&self.devices.len()),
            "use 2 to 10000 bound devices"
        );
        ensure!(
            (1..=300).contains(&self.hold_seconds),
            "holdSeconds must be 1 to 300"
        );
        ensure!(
            (1..=1000).contains(&self.sample_count),
            "sampleCount must be 1 to 1000"
        );
        ensure!(
            (1..=128).contains(&self.ramp_parallelism),
            "rampParallelism must be 1 to 128"
        );
        let mut unique = HashSet::new();
        for device in &self.devices {
            ensure!(
                unique.insert(&device.device_session),
                "use distinct device sessions"
            );
        }
        Ok(())
    }
}

struct LiveLink {
    runtime: ProtocolClientRuntime,
    session: SessionHandle,
    background_reader: Option<tokio::task::JoinHandle<im_protocol::ProtocolResult<()>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadReceipt {
    gate: &'static str,
    app_id: i64,
    authenticated_connections: usize,
    ramp_seconds: f64,
    hold_seconds: f64,
    sample_count: usize,
    delivery_p95_ms: f64,
    checked_at: String,
}

/// Detects a closed or replaced Noise session within the measured connection window.
fn check_links(links: &[LiveLink]) -> Result<()> {
    for (index, link) in links.iter().enumerate() {
        let client = link.runtime.client();
        let still_authenticated = client.session_handle().is_some_and(|current| {
            Arc::ptr_eq(&link.session.session, &current.session)
                && current.session.lock().is_authenticated()
        });
        ensure!(
            still_authenticated
                && client.get_connection_state() == ConnectionState::Authenticated
                && link
                    .background_reader
                    .as_ref()
                    .is_none_or(|reader| !reader.is_finished()),
            "connection {} closed, lost authentication or changed its Noise session",
            index + 1
        );
    }
    Ok(())
}

/// Uses the nearest rank percentile over actual committed message timings.
fn p95_ms(samples: &mut [Duration]) -> f64 {
    samples.sort_unstable();
    samples[(95 * samples.len()).div_ceil(100) - 1].as_secs_f64() * 1000.0
}

/// Measures real private message delivery after the complete pool has connected.
async fn measure(
    links: &[LiveLink],
    ramp: Duration,
    hold: Duration,
    sample_count: usize,
) -> Result<LoadReceipt> {
    let probe = DeliveryProbe::new(&links[0].runtime, &links[1].runtime).await?;
    check_links(links)?;
    let started = Instant::now();
    let deadline = started + hold;
    let samples = async {
        let mut timings = Vec::with_capacity(sample_count);
        let spacing = hold / sample_count as u32;
        for index in 0..sample_count {
            tokio::time::sleep_until(started + spacing * index as u32).await;
            timings.push(probe.send().await?.1);
        }
        tokio::time::sleep_until(deadline).await;
        Ok::<_, anyhow::Error>(timings)
    };
    let supervise = async {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            if let Err(error) = check_links(links) {
                return Err(error);
            }
        }
    };
    let mut timings = tokio::select! {
        result = samples => result?,
        result = supervise => return result,
    };
    check_links(links)?;
    Ok(LoadReceipt {
        gate: "im-load",
        app_id: links[0]
            .runtime
            .app_id()
            .map_err(|error| stage_error("IM app ID", error))?,
        authenticated_connections: links.len(),
        ramp_seconds: ramp.as_secs_f64(),
        hold_seconds: started.elapsed().as_secs_f64(),
        sample_count,
        delivery_p95_ms: p95_ms(&mut timings),
        checked_at: chrono::Utc::now().to_rfc3339(),
    })
}

/// Connects the supplied devices through Auth and returns one JSON receipt on success.
pub(super) async fn run() -> Result<String> {
    let input: LoadInput = read_input(16 * 1024 * 1024)?;
    input.validate()?;
    let provider = ImCredentialProvider::new(&input.auth_origin)
        .map_err(|error| stage_error("Auth origin", error))?;
    let devices = input
        .devices
        .into_iter()
        .map(SeedDevice::parse)
        .collect::<Result<Vec<_>>>()?;
    let provider = &provider;
    let app_ref = &input.wire_app_ref;
    let pool = LocalPoolHandle::new(4);
    let readers = &pool;
    let ramp_started = Instant::now();
    let links: Vec<LiveLink> = stream::iter(devices.into_iter().enumerate())
        .map(|(index, device)| async move {
            let connect = async {
                if index < 2 {
                    device.connect(provider, app_ref).await
                } else {
                    device.connect_background(provider, app_ref).await
                }
            };
            let runtime = tokio::time::timeout(Duration::from_secs(30), connect)
                .await
                .with_context(|| format!("connection {} timed out", index + 1))?
                .map_err(|error| stage_error("credentials or handshake", error))
                .with_context(|| format!("connection {}", index + 1))?;
            let session = runtime
                .client()
                .session_handle()
                .context("missing authenticated Noise session")?;
            let background_reader = (index >= 2).then(|| {
                let client = runtime.client();
                readers.spawn_pinned(move || async move { client.receive_loop().await })
            });
            Ok::<_, anyhow::Error>(LiveLink {
                runtime,
                session,
                background_reader,
            })
        })
        .buffered(input.ramp_parallelism)
        .try_collect()
        .await?;
    let ramp = ramp_started.elapsed();

    let result = async {
        let app = links[0]
            .runtime
            .app_id()
            .map_err(|error| stage_error("IM app ID", error))?;
        let mut devices = HashSet::new();
        for link in &links {
            let scope = ProtocolClientRpcTransport::from_runtime(&link.runtime)
                .envelope_sync_scope()
                .context("missing envelope scope")?;
            ensure!(
                scope.app_id == app && devices.insert(scope.device_ref),
                "load requires distinct devices from the same IM app"
            );
        }
        measure(
            &links,
            ramp,
            Duration::from_secs(input.hold_seconds),
            input.sample_count,
        )
        .await
    }
    .await;
    let closed: Vec<_> = stream::iter(&links)
        .map(|link| async {
            let result = link.runtime.disconnect().await;
            if let Some(reader) = &link.background_reader {
                reader.abort();
            }
            result
        })
        .buffer_unordered(input.ramp_parallelism)
        .collect()
        .await;
    let receipt = result?;
    for outcome in closed {
        outcome.map_err(|error| stage_error("disconnect load client", error))?;
    }
    Ok(serde_json::to_string(&receipt)?)
}
