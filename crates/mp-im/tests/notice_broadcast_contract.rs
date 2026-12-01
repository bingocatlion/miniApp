#![cfg(feature = "server")]

use std::sync::{Arc, Mutex};

use im_protocol::protocol::{
    peer, uk_message, uk_update, uk_updates, UkUpdate, UkUpdates, UpdatesCtor,
};
use im_protocol::server::{ConnectionRole, InMemoryServerStorage, MessageServer, ServerConfig};
use im_protocol::transport::Connection;
use im_protocol::wire2::{channel::SecureSink, uk};
use im_protocol::{ProtocolError, ProtocolResult};
use mp_im::push::device_presence::local_online_update_devices;
use mp_im::routing::broadcast::{
    broadcast_channel_notice, broadcast_user_notices, prepare_user_notice, NoticeUpdates,
};
use mp_im::routing::topic::ChannelTopic;
use mp_im::routing::update_state::{ChannelStateSnapshot, UpdateStateSnapshot};
use tokio::sync::{mpsc, RwLock};

const APP: i64 = 7;
const OTHER_APP: i64 = 8;
const ACCOUNT: i64 = 20;
const CHANNEL: i64 = 30;
const DEVICE: i64 = 40;
const FULL_PTS: i64 = (1 << 32) + 10;
const FULL_SEQ: i64 = (1 << 32) + 11;

#[derive(Clone, Debug, PartialEq)]
enum Write {
    Account(i64, i64, UpdateStateSnapshot, UkUpdate),
    Channel(ChannelTopic, i64, UkUpdate),
}

#[derive(Default)]
struct Store(Mutex<Vec<Write>>);

impl NoticeUpdates for Store {
    fn allocate_account(&self, app_id: i64, user_id: i64) -> ProtocolResult<UpdateStateSnapshot> {
        assert_eq!(app_id, APP);
        if user_id != ACCOUNT {
            return Err(ProtocolError::InternalError(
                "account counter unavailable".into(),
            ));
        }
        Ok(UpdateStateSnapshot {
            pts: FULL_PTS,
            seq: FULL_SEQ,
            date: 17,
            qts: 0,
        })
    }

    fn record_account(
        &self,
        app_id: i64,
        user_id: i64,
        state: UpdateStateSnapshot,
        update: UkUpdate,
    ) {
        self.0
            .lock()
            .unwrap()
            .push(Write::Account(app_id, user_id, state, update));
    }

    fn allocate_channel(&self, topic: ChannelTopic) -> ProtocolResult<ChannelStateSnapshot> {
        assert_eq!(topic.app_id, APP);
        if topic.channel_id != CHANNEL {
            return Err(ProtocolError::InternalError(
                "channel counter unavailable".into(),
            ));
        }
        Ok(ChannelStateSnapshot {
            pts: FULL_PTS,
            date: 18,
        })
    }

    fn record_channel(&self, topic: ChannelTopic, pts: i64, update: UkUpdate) {
        self.0
            .lock()
            .unwrap()
            .push(Write::Channel(topic, pts, update));
    }
}

struct Capture(&'static str, mpsc::UnboundedSender<Vec<u8>>);

#[async_trait::async_trait]
impl Connection for Capture {
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        self.1.send(data.to_vec()).unwrap();
        Ok(())
    }

    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        unimplemented!("notice fixtures are outbound only")
    }

    async fn close(&mut self) -> ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        !self.1.is_closed()
    }

    fn connection_id(&self) -> String {
        self.0.into()
    }

    fn remote_addr(&self) -> Option<String> {
        None
    }
}

impl SecureSink for Capture {}

/// Registers an authenticated link with an explicit role and application scope.
async fn bind(
    server: &MessageServer<InMemoryServerStorage>,
    id: &'static str,
    app_id: i64,
    device_id: i64,
    role: ConnectionRole,
) -> mpsc::UnboundedReceiver<Vec<u8>> {
    let (send, receive) = mpsc::unbounded_channel();
    server
        .register_device_connection(device_id, Capture(id, send))
        .await
        .unwrap();
    server
        .bind_authenticated_connection(
            id,
            device_id,
            1,
            ACCOUNT,
            app_id,
            "auth".into(),
            "tenant".into(),
        )
        .unwrap();
    server
        .online_registry()
        .mark_connection_role(id, role)
        .unwrap();
    receive
}

/// Reads the compatibility batch from the actual online registry transport.
fn read_packet(receiver: &mut mpsc::UnboundedReceiver<Vec<u8>>) -> UkUpdates {
    let bytes = receiver.try_recv().expect("scoped link receives a notice");
    uk::decode_push(&uk::decode_serialized_push(&bytes).unwrap()).unwrap()
}

/// Opens the common Updates batch used by both old-format notice types.
fn batch(packet: UkUpdates) -> UpdatesCtor {
    let Some(uk_updates::Kind::Updates(batch)) = packet.kind else {
        panic!("expected one notice batch");
    };
    batch
}

#[tokio::test]
async fn should_record_and_deliver_compatibility_notices_only_in_the_selected_app() {
    let server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    let mut selected = bind(&server, "same-app", APP, DEVICE, ConnectionRole::Normal).await;
    let mut other = bind(
        &server,
        "other-app",
        OTHER_APP,
        DEVICE,
        ConnectionRole::Normal,
    )
    .await;
    let store = Store::default();

    assert_eq!(
        broadcast_user_notices(&server, &store, APP, &[ACCOUNT], "account notice")
            .await
            .unwrap(),
        1
    );
    let account_packet = read_packet(&mut selected);
    assert!(other.try_recv().is_err());
    let account_batch = batch(account_packet.clone());
    assert_eq!((account_batch.date, account_batch.seq), (17, i32::MAX));
    let Some(uk_update::Kind::UpdateNewMessage(account)) = &account_batch.updates[0].kind else {
        panic!("expected account update");
    };
    let Some(uk_message::Kind::MessageZymix(account_message)) = account
        .message
        .as_ref()
        .and_then(|message| message.kind.as_ref())
    else {
        panic!("expected account notice payload");
    };
    assert_eq!(
        (
            account.pts,
            account_message.id,
            account_message.payload.as_str()
        ),
        (i32::MAX, i32::MAX, "account notice")
    );
    assert!(
        matches!(account_message.peer_id.as_ref().and_then(|peer| peer.kind.as_ref()), Some(peer::Kind::PeerUser(user)) if user.user_id == ACCOUNT && user.app_id.is_none())
    );

    let prepared = prepare_user_notice(&store, APP, ACCOUNT, "account notice").unwrap();
    assert_eq!(
        (prepared.app_id, prepared.protocol_user_id, prepared.updates),
        (APP, ACCOUNT, account_packet)
    );

    let topic = ChannelTopic::new(APP, CHANNEL).unwrap();
    assert_eq!(
        broadcast_channel_notice(&server, &store, topic, &[ACCOUNT], "channel notice")
            .await
            .unwrap(),
        1
    );
    let channel_batch = batch(read_packet(&mut selected));
    assert!(other.try_recv().is_err());
    assert_eq!((channel_batch.date, channel_batch.seq), (18, 0));
    let Some(uk_update::Kind::UpdateNewChannelMessage(channel)) = &channel_batch.updates[0].kind
    else {
        panic!("expected channel update");
    };
    let Some(uk_message::Kind::MessageZymix(channel_message)) = channel
        .message
        .as_ref()
        .and_then(|message| message.kind.as_ref())
    else {
        panic!("expected channel notice payload");
    };
    assert_eq!(
        (
            channel.pts,
            channel_message.id,
            channel_message.payload.as_str()
        ),
        (i32::MAX, i32::MAX, "channel notice")
    );
    assert!(
        matches!(channel_message.peer_id.as_ref().and_then(|peer| peer.kind.as_ref()), Some(peer::Kind::PeerChannel(channel)) if channel.channel_id == CHANNEL && channel.app_id == Some(APP))
    );

    assert!(
        broadcast_user_notices(&server, &store, APP, &[ACCOUNT + 1], "unallocated")
            .await
            .is_err()
    );
    assert!(broadcast_channel_notice(
        &server,
        &store,
        ChannelTopic::new(APP, CHANNEL + 1).unwrap(),
        &[ACCOUNT],
        "unallocated"
    )
    .await
    .is_err());
    assert!(selected.try_recv().is_err());
    assert!(other.try_recv().is_err());
    let writes = store.0.lock().unwrap();
    let account_record = Write::Account(
        APP,
        ACCOUNT,
        UpdateStateSnapshot {
            pts: FULL_PTS,
            seq: FULL_SEQ,
            date: 17,
            qts: 0,
        },
        account_batch.updates[0].clone(),
    );
    assert_eq!(
        writes.as_slice(),
        &[
            account_record.clone(),
            account_record,
            Write::Channel(topic, FULL_PTS, channel_batch.updates[0].clone())
        ]
    );
}

/// Online presence excludes foreign apps and roles that cannot accept realtime updates.
#[tokio::test]
async fn should_list_each_scoped_pushable_device_until_its_last_link_closes() {
    let server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    let _primary = bind(&server, "primary", APP, DEVICE, ConnectionRole::Normal).await;
    let _sibling = bind(&server, "sibling", APP, DEVICE, ConnectionRole::Normal).await;
    let _foreign = bind(
        &server,
        "foreign",
        OTHER_APP,
        DEVICE + 1,
        ConnectionRole::Normal,
    )
    .await;
    let _transfer = bind(
        &server,
        "transfer",
        APP,
        DEVICE + 2,
        ConnectionRole::FileTransferOnly,
    )
    .await;
    let registry = Arc::clone(server.online_registry());
    let server = RwLock::new(server);

    assert_eq!(
        local_online_update_devices(&server, APP, ACCOUNT).await,
        [DEVICE].into()
    );
    assert_eq!(
        local_online_update_devices(&server, OTHER_APP, ACCOUNT).await,
        [DEVICE + 1].into()
    );
    assert!(local_online_update_devices(&server, APP, ACCOUNT + 1)
        .await
        .is_empty());
    assert!(local_online_update_devices(&server, 0, ACCOUNT)
        .await
        .is_empty());

    registry.unregister_connection("primary").unwrap();
    assert_eq!(
        local_online_update_devices(&server, APP, ACCOUNT).await,
        [DEVICE].into()
    );
    registry.unregister_connection("sibling").unwrap();
    assert!(local_online_update_devices(&server, APP, ACCOUNT)
        .await
        .is_empty());
}
