//! Going on at once with what a limit of an account of several members stopped (ADR 0147).
//!
//! | Route | Procedure | Answer |
//! |---|---|---|
//! | `POST /api/account/go-on` | `goOnInAccount` | 200 `{threads}`: how many of the caller's runs were asked to go on |

use axum::Json;
use axum::extract::{Extension, State};
use orch_ports::{Ports, Principal};
use serde::Serialize;

use crate::ApiState;
use crate::problem::ApiError;

/// Contract `AccountRuns`.
#[derive(Serialize)]
pub(crate) struct View {
    threads: u32,
}

/// `goOnInAccount`: `{"threads": 0}` for who acts for themselves.
pub(crate) async fn go_on<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(principal): Extension<Principal>,
) -> Result<Json<View>, ApiError> {
    let threads = state.app.go_on_now(&principal.user).await?;
    Ok(Json(View { threads }))
}
