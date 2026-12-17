//! The daemon's HTTP API (spec 1.8): JSON over HTTP on a loopback port. The proxy forwards the
//! API hostname to it, so from outside it is HTTPS on the API host only.

use std::convert::Infallible;
use std::sync::Arc;

use bytes::Bytes;
use crabploy_types::{code, ErrorBody, ErrorResponse, HealthResponse};
use http_body_util::{combinators::BoxBody, BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{de::DeserializeOwned, Serialize};
use tokio::net::TcpListener;

use crate::auth;
use crate::state::State;

pub type ApiBody = BoxBody<Bytes, Infallible>;

/// Request bodies are small JSON documents.
const MAX_BODY: usize = 1024 * 1024;

pub fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<ApiBody> {
    let body = serde_json::to_vec(value).expect("serializable response");
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body)).boxed())
        .expect("response")
}

pub fn error(status: StatusCode, err: ErrorBody) -> Response<ApiBody> {
    json(status, &ErrorResponse::new(err))
}

/// The HTTP status for an error code.
pub fn status_for(code_str: &str) -> StatusCode {
    match code_str {
        code::UNAUTHORIZED => StatusCode::UNAUTHORIZED,
        code::FORBIDDEN | code::PROTECTED => StatusCode::FORBIDDEN,
        code::NOT_FOUND | code::NO_PREVIOUS => StatusCode::NOT_FOUND,
        code::BAD_REQUEST => StatusCode::BAD_REQUEST,
        code::CONFLICT => StatusCode::CONFLICT,
        code::DOCKER_UNAVAILABLE => StatusCode::SERVICE_UNAVAILABLE,
        // A rejected deploy is not a server fault: the request was valid, the new version was bad.
        code::PULL_FAILED | code::HEALTH_CHECK_FAILED | code::START_FAILED => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub fn error_for(err: ErrorBody) -> Response<ApiBody> {
    error(status_for(&err.code), err)
}

pub async fn read_json<T: DeserializeOwned>(
    req: Request<Incoming>,
) -> Result<T, Response<ApiBody>> {
    let bytes = Limited::new(req.into_body(), MAX_BODY)
        .collect()
        .await
        .map_err(|_| {
            error_for(ErrorBody::new(
                code::BAD_REQUEST,
                "request body too large or unreadable",
            ))
        })?
        .to_bytes();
    serde_json::from_slice(&bytes).map_err(|e| {
        error_for(ErrorBody::new(
            code::BAD_REQUEST,
            format!("invalid JSON body: {e}"),
        ))
    })
}

/// Which route a request is for.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Health,
    Status,
    Deploys { app: String },
    Deploy { app: String },
    Rollback { app: String },
    Logs { app: String },
    Destroy { app: String },
    Cleanup,
    NotFound,
    MethodNotAllowed,
}

pub fn route(method: &Method, path: &str) -> Route {
    let Some(rest) = path.strip_prefix("/v1/") else {
        return Route::NotFound;
    };
    let seg: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    match (seg.as_slice(), method) {
        (["health"], &Method::GET) => Route::Health,
        (["status"], &Method::GET) => Route::Status,
        (["apps", app, "deploys"], &Method::GET) => Route::Deploys {
            app: app.to_string(),
        },
        (["apps", app, "deploys"], &Method::POST) => Route::Deploy {
            app: app.to_string(),
        },
        (["apps", app, "rollback"], &Method::POST) => Route::Rollback {
            app: app.to_string(),
        },
        (["apps", app, "logs"], &Method::GET) => Route::Logs {
            app: app.to_string(),
        },
        (["apps", app], &Method::DELETE) => Route::Destroy {
            app: app.to_string(),
        },
        (["cleanup"], &Method::POST) => Route::Cleanup,
        (["health"] | ["status"] | ["cleanup"], _)
        | (["apps", _, "deploys" | "rollback" | "logs"], _)
        | (["apps", _], _) => Route::MethodNotAllowed,
        _ => Route::NotFound,
    }
}

fn authorized(state: &State, req: &Request<Incoming>) -> bool {
    let header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    auth::bearer(header).is_some_and(|t| auth::verify(&state.cfg.bootstrap_key_hash, t))
}

pub async fn handle(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let route_ = route(req.method(), req.uri().path());
    match route_ {
        Route::Health => {
            return json(
                StatusCode::OK,
                &HealthResponse {
                    ok: true,
                    version: env!("CARGO_PKG_VERSION").into(),
                },
            )
        }
        Route::NotFound => {
            return error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, "no such route"),
            )
        }
        _ => {}
    }
    // Everything else needs a valid token. Check it before even saying "wrong method".
    if !authorized(&state, &req) {
        return error(
            StatusCode::UNAUTHORIZED,
            ErrorBody::new(code::UNAUTHORIZED, "missing or invalid token")
                .hint("Run `crabploy login <server-url> --token <key>`."),
        );
    }
    match route_ {
        Route::MethodNotAllowed => error(
            StatusCode::METHOD_NOT_ALLOWED,
            ErrorBody::new(code::BAD_REQUEST, "method not allowed"),
        ),
        _ => crate::routes::dispatch(state, route_, req).await,
    }
}

pub async fn serve(listener: TcpListener, state: Arc<State>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| {
                let state = state.clone();
                async move { Ok::<_, Infallible>(handle(state, req).await) }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_table() {
        use Route::*;
        assert_eq!(route(&Method::GET, "/v1/health"), Health);
        assert_eq!(route(&Method::GET, "/v1/status"), Status);
        assert_eq!(
            route(&Method::POST, "/v1/apps/myapp/deploys"),
            Deploy {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::GET, "/v1/apps/myapp/deploys"),
            Deploys {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::POST, "/v1/apps/myapp/rollback"),
            Rollback {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::GET, "/v1/apps/myapp/logs"),
            Logs {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::DELETE, "/v1/apps/myapp"),
            Destroy {
                app: "myapp".into()
            }
        );
        assert_eq!(
            route(&Method::GET, "/v1/apps/myapp/rollback"),
            MethodNotAllowed
        );
        assert_eq!(route(&Method::POST, "/v1/status"), MethodNotAllowed);
        assert_eq!(route(&Method::GET, "/v1/nope"), NotFound);
        assert_eq!(route(&Method::GET, "/health"), NotFound);
    }

    #[test]
    fn status_mapping() {
        assert_eq!(status_for(code::UNAUTHORIZED), StatusCode::UNAUTHORIZED);
        assert_eq!(status_for(code::CONFLICT), StatusCode::CONFLICT);
        assert_eq!(
            status_for(code::HEALTH_CHECK_FAILED),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            status_for("something-new"),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
