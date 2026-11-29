//! Scoped routing for an incoming, persisted v2 plain direct message.

pub(crate) use mp_im::push::plain_dm::retry_position;
#[cfg(feature = "diesel-backend")]
pub(crate) use mp_im::push::plain_dm::{read_route, retry_event_id};
