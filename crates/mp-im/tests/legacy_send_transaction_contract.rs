#![cfg(feature = "server")]

use std::convert::Infallible;

use im_protocol::protocol::{uk_update, UkUpdate, UpdateNewMessageCtor};
use mp_im::routing::send::store::transaction::{
    accept_in_transaction, PriorTransactionSend, SendTransaction,
};
use mp_im::routing::send::store::SendPlan;
use mp_im::routing::send::{SendOutcome, SendTarget};
use mp_im::updates::types::{UpdateMessage, UpdatePartitionKey};

#[derive(Debug, PartialEq, Eq)]
enum Write {
    Lookup(u8),
    Pts(i64),
    Seq(i64),
    Message(u8, i32),
    Update(i64),
}

#[derive(Default)]
struct RecordingTransaction {
    writes: Vec<Write>,
    position: i64,
}

/// Extracts the account and verifies the partition scope used for the send.
fn account(key: UpdatePartitionKey) -> i64 {
    let UpdatePartitionKey::User {
        app_id: 411,
        user_id,
    } = key
    else {
        panic!("expected an account partition in the send application");
    };
    user_id
}

impl SendTransaction<u8> for RecordingTransaction {
    type Error = Infallible;

    fn find_prior(
        &mut self,
        app_id: i64,
        message: &u8,
    ) -> Result<Option<PriorTransactionSend>, Self::Error> {
        assert_eq!(app_id, 411);
        self.writes.push(Write::Lookup(*message));
        Ok(None)
    }

    fn next_pts(&mut self, key: UpdatePartitionKey) -> Result<i64, Self::Error> {
        self.writes.push(Write::Pts(account(key)));
        self.position += 1;
        Ok(self.position)
    }

    fn next_account_seq(&mut self, key: UpdatePartitionKey) -> Result<i64, Self::Error> {
        let user_id = account(key);
        self.writes.push(Write::Seq(user_id));
        Ok(user_id + 90)
    }

    fn insert_message(&mut self, message: u8, id: i32) -> Result<bool, Self::Error> {
        self.writes.push(Write::Message(message, id));
        Ok(true)
    }

    fn append_update(
        &mut self,
        key: UpdatePartitionKey,
        update: &UpdateMessage,
    ) -> Result<(), Self::Error> {
        assert_eq!(account(key), update.user_id);
        self.writes.push(Write::Update(update.user_id));
        Ok(())
    }
}

#[test]
fn should_lock_accounts_in_order_and_return_sender_first_when_accepting_a_batch() {
    // given
    let mut transaction = RecordingTransaction::default();
    let plan = SendPlan {
        app_id: 411,
        sender_id: 5,
        sender_device_id: 22,
        target: SendTarget::Users {
            recipients: vec![7, 3, 5, 7],
        },
        messages: vec![8, 9],
        build_update: &|target| {
            assert_eq!(target.message_id, 2);
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                    message: None,
                    pts: target.pts as i32,
                    pts_count: 1,
                })),
            }
        },
    };

    // when
    let outcome = accept_in_transaction(&mut transaction, &plan, 411, vec![8, 9]).unwrap();

    // then
    let SendOutcome::Accepted {
        message_ids,
        updates,
        publish_pending,
    } = outcome
    else {
        panic!("expected a newly committed send");
    };
    assert_eq!(message_ids, [2, 3]);
    assert_eq!(
        updates
            .iter()
            .map(|update| (update.user_id, update.message.device_id))
            .collect::<Vec<_>>(),
        [(5, 22), (3, 0), (7, 0)]
    );
    assert!(publish_pending);
    assert_eq!(
        transaction.writes,
        [
            Write::Lookup(8),
            Write::Lookup(9),
            Write::Pts(3),
            Write::Seq(3),
            Write::Pts(5),
            Write::Pts(5),
            Write::Seq(5),
            Write::Pts(7),
            Write::Seq(7),
            Write::Message(8, 2),
            Write::Message(9, 3),
            Write::Update(3),
            Write::Update(5),
            Write::Update(7),
        ]
    );
}
