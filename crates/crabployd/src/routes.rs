//! Authenticated route handlers (filled in by tasks S1.6 to S1.8).

use std::sync::Arc;

use crabploy_types::{code, ErrorBody};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};

use crate::api::{error, ApiBody, Route};
use crate::state::State;

pub async fn dispatch(
    _state: Arc<State>,
    route: Route,
    _req: Request<Incoming>,
) -> Response<ApiBody> {
    error(
        StatusCode::NOT_FOUND,
        ErrorBody::new(code::NOT_FOUND, format!("not implemented yet: {route:?}")),
    )
}
