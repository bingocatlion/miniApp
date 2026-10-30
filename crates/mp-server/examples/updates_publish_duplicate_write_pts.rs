//! Publish duplicate `UpdatesEvent::WritePts` events to a real MQ backend.
//!
//! This helper is intentionally small and is used by the service-process smoke
//! script to verify that real backend consumers keep PTS writes idempotent.

#[cfg(not(feature = "mq-nats"))]
fn main() {
    eprintln!(
        "Example 'updates_publish_duplicate_write_pts' requires feature 'mq-nats', 'mq-kafka', 'mq-redpanda', or 'mq-robustmq'."
    );
}

#[cfg(feature = "mq-nats")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::env;

    use im_protocol::protocol::UkUpdate;
    use mp_server::mq::{
        create_adapter, KafkaConfig, Message, MqBackend, MqConfig, NatsConfig, RedpandaConfig,
        RobustMqConfig,
    };
    use mp_server::updates::types::{
        encode_event_msgpack, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    };

    const TOPIC: &str = "updates.events";

    fn parse_backend(raw: &str) -> Result<MqBackend, Box<dyn std::error::Error>> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nats" => Ok(MqBackend::Nats),
            "kafka" => Ok(MqBackend::Kafka),
            "redpanda" => Ok(MqBackend::Redpanda),
            "robustmq" | "rabbitmq" => Ok(MqBackend::RobustMQ),
            other => {
                Err(format!("unsupported SERVICE_MQ_BACKEND for duplicate helper: {other}").into())
            }
        }
    }

    fn parse_env_i64(name: &str, default: i64) -> Result<i64, Box<dyn std::error::Error>> {
        Ok(env::var(name)
            .ok()
            .filter(|value| !value.is_empty())
            .map(|value| value.parse::<i64>())
            .transpose()?
            .unwrap_or(default))
    }

    let backend = env::var("SERVICE_MQ_BACKEND")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| parse_backend(&value))
        .transpose()?
        .unwrap_or(MqBackend::Nats);
    let endpoint = match backend {
        MqBackend::Nats => env::var("EVENT_BUS_NATS_URL")
            .or_else(|_| env::var("MQ__ENDPOINT"))
            .unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string()),
        MqBackend::Kafka | MqBackend::Redpanda => env::var("EVENT_BUS_KAFKA_BROKERS")
            .or_else(|_| env::var("MQ__ENDPOINT"))
            .unwrap_or_else(|_| "127.0.0.1:9092".to_string()),
        MqBackend::RobustMQ => env::var("MQ__ENDPOINT")
            .unwrap_or_else(|_| "amqp://guest:guest@127.0.0.1:5672/%2f".to_string()),
        _ => return Err(format!("unsupported SERVICE_MQ_BACKEND: {backend:?}").into()),
    };
    let subject_prefix = env::var("EVENT_BUS_NATS_SUBJECT_PREFIX")
        .or_else(|_| env::var("MQ__NATS__SUBJECT_PREFIX"))
        .ok()
        .filter(|value| !value.is_empty());
    let use_jetstream = env::var("EVENT_BUS_NATS_JETSTREAM")
        .or_else(|_| env::var("MQ__NATS__USE_JETSTREAM"))
        .ok()
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(true);
    let consumer_group = env::var("EVENT_BUS_KAFKA_WRITE_CONSUMER_GROUP")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            Some(format!(
                "updates-publish-duplicate-write-pts-{}",
                uuid::Uuid::new_v4().simple()
            ))
        });
    let kafka_compression = env::var("EVENT_BUS_KAFKA_COMPRESSION")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_string());
    let kafka_acks = env::var("EVENT_BUS_KAFKA_ACKS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "all".to_string());

    let app_id = parse_env_i64("APP_ID", 9)?;
    let user_id = parse_env_i64("USER_ID", 42)?;
    let device_id = parse_env_i64("DEVICE_ID", 3)?;
    let pts = parse_env_i64("PTS", 1)?;
    let seq = parse_env_i64("SEQ", pts)?;
    let publish_count = env::var("PUBLISH_COUNT")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| value.parse::<usize>())
        .transpose()?
        .unwrap_or(2);

    let config = MqConfig::builder()
        .backend(backend)
        .endpoint(endpoint)
        .client_id("updates-publish-duplicate-write-pts")
        .nats(NatsConfig {
            subject_prefix,
            use_jetstream,
            ..NatsConfig::default()
        })
        .kafka(KafkaConfig {
            group_id: consumer_group.clone(),
            acks: kafka_acks,
            compression: kafka_compression.clone(),
            ..KafkaConfig::default()
        })
        .redpanda(RedpandaConfig {
            group_id: consumer_group,
            compression: kafka_compression,
        })
        .robustmq(RobustMqConfig {
            durable: true,
            auto_delete: false,
            ..RobustMqConfig::default()
        })
        .build()
        .map_err(|error| format!("build MQ config: {error}"))?;
    let adapter = create_adapter(&config).await?;
    adapter.create_topic(TOPIC, 1, 1).await?;

    let partition = UpdatePartitionKey::User { app_id, user_id };
    let event = UpdatesEvent::WritePts(UpdateMessage {
        app_id,
        channel_id: None,
        user_id,
        device_id,
        pts,
        qts: 0,
        seq,
        pts_count: if pts > 0 { 1 } else { 0 },
        qts_count: 0,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
        event_id: None,
        update: UkUpdate { kind: None },
    });
    let payload = encode_event_msgpack(&event)?;
    let key = partition.to_db_key();
    let message = Message::builder()
        .payload(payload)
        .key(key.as_bytes().to_vec())
        .build();

    for _ in 0..publish_count {
        adapter.send_message(TOPIC, message.clone()).await?;
    }

    println!(
        "updates_publish_duplicate_write_pts ok: backend={backend} topic={TOPIC} partition_key={key} app_id={app_id} user_id={user_id} device_id={device_id} pts={pts} seq={seq} publish_count={publish_count}"
    );

    Ok(())
}
