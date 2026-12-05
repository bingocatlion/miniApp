//! Signed delivery of queued distribution events.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use mp_contract::{DistEventsBatch, DistEventsBatchRequest};
use serde::Deserialize;
use uuid::Uuid;

use super::{
    queue::{encoded_len, Attempt, PendingEvents},
    EVENT_BATCH_MAX,
};
use crate::{facade::signed_post_size, MpSdk, SdkError, SdkResult};

const BATCH_MAX_BYTES: usize = 1024 * 1024;
const ATTEMPT_LEASE: Duration = Duration::seconds(30);
const DEFAULT_RETRY_DELAY: Duration = Duration::seconds(30);

/// Result of one attempt to flush an application's event queue.
#[derive(Debug, PartialEq, Eq)]
pub enum EventFlush {
    /// The local queue has no pending records.
    Empty,
    /// A running attempt or server delay prevents a new attempt before this time.
    Deferred {
        /// Earliest UTC time for another attempt.
        not_before: DateTime<Utc>,
    },
    /// The platform counted every item in the submitted batch.
    Delivered {
        /// Number accepted by the platform.
        accepted: usize,
        /// Number explicitly dropped by the platform.
        dropped: usize,
    },
}

impl MpSdk {
    /// Sends one signed catalog batch for an application and applies its receipt.
    pub async fn flush_events(
        &self,
        app_id: &str,
        dimina: &str,
        os: &str,
    ) -> SdkResult<EventFlush> {
        let queue = self.event_queue(app_id)?;
        let device = self.device_sessions()?.metadata();
        let request = DistEventsBatchRequest {
            device: device.device.clone(),
            dimina: dimina.to_owned(),
            events: Vec::new(),
            os: os.to_owned(),
            sdk: device.sdk.clone(),
        };
        let (id, request) = match queue
            .transact(true, move |pending| {
                pending.claim(request, crate::time::utc_now())
            })
            .await?
        {
            Claim::Ready { id, request } => (id, request),
            Claim::Unchanged(status) => return Ok(status),
        };
        let result = deliver(self, &request).await;
        let delivered = matches!(&result, Ok(EventFlush::Delivered { .. }));
        let retry_at = match &result {
            Ok(EventFlush::Deferred { not_before }) => Some(*not_before),
            _ => None,
        };
        queue
            .transact(true, move |pending| {
                pending.finish(id, request, delivered, retry_at);
                Ok(())
            })
            .await?;
        result
    }
}

enum Claim {
    Ready {
        id: Uuid,
        request: DistEventsBatchRequest,
    },
    Unchanged(EventFlush),
}

impl PendingEvents {
    /// Claims a bounded prefix for delivery or reports the active fence.
    fn claim(&mut self, mut batch: DistEventsBatchRequest, now: DateTime<Utc>) -> SdkResult<Claim> {
        if self.records.is_empty() {
            return Ok(Claim::Unchanged(EventFlush::Empty));
        }
        if let Some(not_before) = self.retry_at.filter(|when| *when > now).or_else(|| {
            self.attempt
                .map(|active| active.expires_at)
                .filter(|when| *when > now)
        }) {
            return Ok(Claim::Unchanged(EventFlush::Deferred { not_before }));
        }
        let mut bytes = signed_post_size(&batch)?;
        for event in self.records.iter().take(EVENT_BATCH_MAX) {
            let extra = encoded_len(event)? + usize::from(!batch.events.is_empty());
            if bytes + extra > BATCH_MAX_BYTES {
                break;
            }
            bytes += extra;
            batch.events.push(event.clone());
        }
        if batch.events.is_empty() {
            return Err(SdkError::InvalidInput(
                "distribution event does not fit the signed batch".into(),
            ));
        }
        let id = Uuid::new_v4();
        self.attempt = Some(Attempt {
            id,
            expires_at: now + ATTEMPT_LEASE,
        });
        Ok(Claim::Ready { id, request: batch })
    }

    /// Applies a receipt only while this delivery still owns the persisted attempt.
    fn finish(
        &mut self,
        id: Uuid,
        request: DistEventsBatchRequest,
        delivered: bool,
        retry_at: Option<DateTime<Utc>>,
    ) {
        if !self.attempt.is_some_and(|attempt| attempt.id == id) {
            return;
        }
        self.attempt = None;
        self.retry_at = retry_at;
        if delivered {
            let acknowledged: HashSet<String> = request
                .events
                .into_iter()
                .filter_map(|event| event.event_id)
                .collect();
            self.records.retain(|event| {
                event
                    .event_id
                    .as_ref()
                    .is_none_or(|reference| !acknowledged.contains(reference))
            });
        }
    }
}

#[derive(Deserialize)]
struct Receipt {
    accepted: usize,
    dropped: usize,
}

/// Executes the catalog request and requires a receipt covering the complete batch.
async fn deliver(sdk: &MpSdk, request: &DistEventsBatchRequest) -> SdkResult<EventFlush> {
    let reply = sdk.send_host::<DistEventsBatch>(request, &[]).await?;
    let receipt = match reply.decode::<DistEventsBatch>() {
        Err(error) if error.api_code() == Some(1005) => {
            let not_before = retry_deadline(reply.retry_after.as_deref(), crate::time::utc_now());
            return Ok(EventFlush::Deferred { not_before });
        }
        result => result?,
    };
    let invalid = || SdkError::SerializationError("distribution event receipt".into());
    let receipt: Receipt = serde_json::from_value(receipt).map_err(|_| invalid())?;
    if receipt.accepted.checked_add(receipt.dropped) != Some(request.events.len()) {
        return Err(invalid());
    }
    Ok(EventFlush::Delivered {
        accepted: receipt.accepted,
        dropped: receipt.dropped,
    })
}

/// Converts either HTTP date or delta seconds to an absolute scheduling deadline.
fn retry_deadline(header: Option<&str>, now: DateTime<Utc>) -> DateTime<Utc> {
    let Some(value) = header.map(str::trim) else {
        return now + DEFAULT_RETRY_DELAY;
    };
    if let Ok(seconds) = value.parse::<u64>() {
        return i64::try_from(seconds)
            .ok()
            .and_then(Duration::try_seconds)
            .and_then(|delay| now.checked_add_signed(delay))
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
    }
    DateTime::parse_from_rfc2822(value)
        .map(|value| value.with_timezone(&Utc).max(now))
        .unwrap_or_else(|_| now + DEFAULT_RETRY_DELAY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mini_updates::events::DistEvent;

    /// The HTTP date is compared against the receipt time using a deterministic clock.
    #[test]
    fn should_respect_http_date_retry_after_without_preceding_the_clock() {
        // given
        let now = "2026-11-28T00:00:00Z".parse::<DateTime<Utc>>().unwrap();

        // when / then
        assert_eq!(
            retry_deadline(Some("Sat, 28 Nov 2026 00:00:17 GMT"), now),
            now + Duration::seconds(17)
        );
        assert_eq!(
            retry_deadline(Some("Fri, 27 Nov 2026 23:59:59 GMT"), now),
            now
        );
        assert_eq!(
            retry_deadline(Some("malformed"), now),
            now + DEFAULT_RETRY_DELAY
        );
    }

    /// The prefix leaves room for the signed envelope and the service's count limit.
    #[test]
    fn should_claim_a_signed_prefix_within_both_service_batch_limits() {
        // given
        let now = "2026-11-28T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let request = DistEventsBatchRequest {
            device: "device".into(),
            dimina: "4".into(),
            sdk: "1".into(),
            os: "ios".into(),
            events: Vec::new(),
        };
        let event = DistEvent {
            app_id: "app-fixture".into(),
            event_id: Some("first".into()),
            locale: "zh-CN".into(),
            reason: None,
            scene: "1001".into(),
            ts: now.to_rfc3339(),
            r#type: "launch".into(),
            version_code: 1,
        };

        // when / then
        let mut pending = PendingEvents::default();
        pending
            .append(vec![event.clone(); EVENT_BATCH_MAX + 1])
            .unwrap();
        let Claim::Ready {
            request: counted, ..
        } = pending.claim(request.clone(), now).unwrap()
        else {
            panic!("expected a signed batch");
        };
        assert_eq!(counted.events.len(), EVENT_BATCH_MAX);

        let mut pending = PendingEvents::default();
        let large = DistEvent {
            reason: Some("a".repeat(BATCH_MAX_BYTES / 2)),
            ..event
        };
        pending.append(vec![large.clone(), large]).unwrap();
        let Claim::Ready { request: sized, .. } = pending.claim(request, now).unwrap() else {
            panic!("expected a signed batch");
        };
        assert_eq!(sized.events.len(), 1);
        assert!(signed_post_size(&sized).unwrap() <= BATCH_MAX_BYTES);
        assert_eq!(pending.records.len(), 2);
    }
}
