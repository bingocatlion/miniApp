//! Auth tenant transaction adapter for the miniapp SDK authorization policy.

pub(crate) use mp_miniapp::sdk_oauth::postgres::SdkCodeRequest;
use mp_miniapp::sdk_oauth::postgres::{self, SdkCodeDecision};

use super::TenantTx;
use crate::repository::RepositoryError;

/// Issues a code within the platform Auth transaction for the verified tenant.
pub(crate) fn issue_sdk_code(
    conn: &mut diesel::PgConnection,
    input: SdkCodeRequest<'_>,
) -> Result<SdkCodeDecision, RepositoryError> {
    TenantTx::run(conn, input.tenant_id, |conn| {
        postgres::issue_sdk_code(conn, input).map_err(Into::into)
    })
}
