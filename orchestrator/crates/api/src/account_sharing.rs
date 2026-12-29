//! What an account of several members allows of links to its chats (ADR 0152).
//!
//! | Route | Procedure | Answer |
//! |---|---|---|
//! | `GET /api/account/sharing` | `getAccountSharing` | 200 `{widest, installation, canChange}`, for any member |
//! | `PUT /api/account/sharing` | `setAccountSharing` | 200 as above; body `{widest}`, for its owner and its admins |

use axum::Json;
use axum::extract::{Extension, State};
use axum::response::{IntoResponse, Response};
use orch_app::AccountSharingView;
use orch_core::Visibility;
use orch_ports::{Ports, Principal};
use serde::{Deserialize, Serialize};

use crate::ApiState;
use crate::extract::ApiJson;
use crate::problem::ApiError;

/// Contract `AccountSharing`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    widest: Visibility,
    installation: Visibility,
    can_change: bool,
}

/// Contract `SetAccountSharingRequest`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetBody {
    widest: Visibility,
}

fn answer(view: AccountSharingView) -> Response {
    Json(View {
        widest: view.widest,
        installation: view.installation,
        can_change: view.can_change,
    })
    .into_response()
}

/// `getAccountSharing`: 409 `sharing_not_of_account` for who acts for themselves.
pub(crate) async fn get<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(principal): Extension<Principal>,
) -> Result<Response, ApiError> {
    Ok(answer(state.app.account_sharing(&principal).await?))
}

/// `setAccountSharing`: as `getAccountSharing`, 403 `account_managers_only`, and 403 `sharing_disabled` or 409 `over_cap`
/// for more than the deployment allows.
pub(crate) async fn set<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(principal): Extension<Principal>,
    ApiJson(body): ApiJson<SetBody>,
) -> Result<Response, ApiError> {
    Ok(answer(
        state
            .app
            .set_account_sharing(&principal, body.widest)
            .await?,
    ))
}
