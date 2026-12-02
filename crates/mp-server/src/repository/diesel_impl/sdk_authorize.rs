//! Auth tenant transaction adapter for the miniapp SDK authorization policy.

use mp_miniapp::sdk_oauth::postgres::{self, DeveloperCodeDecision, SdkCodeDecision};
pub(crate) use mp_miniapp::sdk_oauth::postgres::{DeveloperCodeRequest, SdkCodeRequest};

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

/// Checks the registered developer client under the same tenant authority as device OAuth.
pub(crate) fn issue_developer_code(
    conn: &mut diesel::PgConnection,
    input: DeveloperCodeRequest<'_>,
) -> Result<DeveloperCodeDecision, RepositoryError> {
    TenantTx::run(conn, input.authorization.tenant_id, |conn| {
        postgres::issue_developer_code(conn, input).map_err(Into::into)
    })
}
