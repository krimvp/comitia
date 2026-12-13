use crate::{valid_token, wire};
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use comitia_service::{Error, Service};
use comitia_telemetry::Telemetry;
use serde_json::json;
use std::{future::IntoFuture, net::SocketAddr, time::Duration};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

pub async fn serve(service: Service, listen: SocketAddr) -> Result<(), &'static str> {
    if !listen.ip().is_loopback() {
        return Err("serve requires a loopback address");
    }
    let listener = TcpListener::bind(listen)
        .await
        .map_err(|_| "cannot bind loopback listener")?;
    let bound = listener
        .local_addr()
        .map_err(|_| "cannot determine listen address")?;
    let telemetry = Telemetry::from_env().await?;
    let app = Router::new()
        .fallback(handle)
        .with_state((service, telemetry.clone()));
    let (shutdown, rx) = oneshot::channel::<()>();
    let server = axum::serve(crate::listener::Bounded::new(listener), app)
        .with_graceful_shutdown(async {
            let _ = rx.await;
        })
        .into_future();
    tokio::pin!(server);
    #[cfg(unix)]
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "cannot install shutdown handler")?;
    #[cfg(unix)]
    let stop = async {
        tokio::select! {
            _ = term.recv()=>{},
            _ = tokio::signal::ctrl_c()=>{},
        }
    };
    #[cfg(not(unix))]
    let stop = tokio::signal::ctrl_c();
    eprintln!("listen=\"{bound}\"");
    let result = tokio::select! {
        result=&mut server=>result.map_err(|_|"HTTP server failed"),
        _=stop=>{
            crate::mcp::shutdown();
            let _=shutdown.send(());
            timeout(Duration::from_secs(10),server).await
                .map_err(|_|"HTTP drain deadline exceeded")
                .and_then(|result|result.map_err(|_|"HTTP server failed"))
        }
    };
    telemetry.shutdown().await;
    result
}

pub(super) fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn token(headers: &HeaderMap) -> Option<&str> {
    let (scheme, credential) = one(headers, "authorization")?.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && valid_token(credential)).then_some(credential)
}

fn json_type(value: &str) -> bool {
    let mut fields = value.split(';');
    fields
        .next()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        && fields.all(|pair| {
            pair.split_once('=').is_some_and(|(key, value)| {
                let key = key.trim();
                let value = value.trim();
                !key.is_empty()
                    && !value.is_empty()
                    && (!key.eq_ignore_ascii_case("charset")
                        || value.eq_ignore_ascii_case("utf-8")
                        || value.eq_ignore_ascii_case("\"utf-8\""))
            })
        })
}

pub(crate) fn classification(error: Error) -> (StatusCode, &'static str) {
    match error {
        Error::Invalid => (StatusCode::BAD_REQUEST, "invalid"),
        Error::Unauthenticated => (StatusCode::UNAUTHORIZED, "unauthenticated"),
        Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        Error::Conflict => (StatusCode::CONFLICT, "conflict"),
        Error::StaleClaim => (StatusCode::CONFLICT, "stale_claim"),
        Error::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

fn failure(id: &str, (status, code): (StatusCode, &str)) -> Response {
    let mut response = (
        status,
        Json(json!({"code":code,"message":code.replace('_'," "),"request_id":id})),
    )
        .into_response();
    if status == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            "Bearer realm=\"comitia\"".parse().unwrap(),
        );
    }
    if status == StatusCode::METHOD_NOT_ALLOWED {
        response
            .headers_mut()
            .insert(header::ALLOW, "POST".parse().unwrap());
    }
    response
}

// These are same-origin browser helpers, never bearer API routes. Redirect
// URIs are policy values, independent of Host or proxy forwarding headers.
async fn browser_auth(service: &Service, route: &str, req: Request) -> Result<Response, Error> {
    let identity = service.identity().filter(|v| v.browser_origin().is_some());
    if route == "auth/options" && req.method() == Method::GET {
        let Some(identity) = identity else {
            return Ok(Json(json!({"enabled":false})).into_response());
        };
        let Some(options) = identity.browser_options().await else {
            return Ok(StatusCode::SERVICE_UNAVAILABLE.into_response());
        };
        return Ok(Json(options).into_response());
    }
    let identity = identity.ok_or(Error::NotFound)?;
    if route != "auth/exchange" || req.method() != Method::POST {
        return Err(Error::NotFound);
    }
    if one(req.headers(), "origin") != identity.browser_origin() {
        return Err(Error::Forbidden);
    }
    if !one(req.headers(), "content-type").is_some_and(json_type)
        || req.headers().contains_key(header::CONTENT_ENCODING)
    {
        return Err(Error::Invalid);
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Grant {
        code: String,
        verifier: String,
    }
    let bytes = timeout(Duration::from_secs(5), to_bytes(req.into_body(), 8192))
        .await
        .map_err(|_| Error::Invalid)?
        .map_err(|_| Error::Invalid)?;
    let grant: Grant = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    let token = identity
        .exchange_code(&grant.code, &grant.verifier)
        .await
        .ok_or(Error::Unauthenticated)?;
    Ok(Json(json!({"access_token":token})).into_response())
}

async fn process(
    service: &Service,
    route: &str,
    req: Request,
    id: &str,
    telemetry: &Telemetry,
) -> Result<Response, Error> {
    if req.uri().query().is_some() {
        return Err(Error::Invalid);
    }
    if matches!(route, "auth/options" | "auth/exchange") {
        return timeout(Duration::from_secs(18), browser_auth(service, route, req))
            .await
            .unwrap_or_else(|_| Ok(StatusCode::SERVICE_UNAVAILABLE.into_response()));
    }
    if req.method() == Method::GET && (route == "healthz" || route == "readyz") {
        if route == "readyz"
            && !timeout(Duration::from_secs(2), service.ready())
                .await
                .unwrap_or(false)
        {
            return Ok(failure(
                id,
                (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            ));
        }
        return Ok(Json(json!({"ok":true})).into_response());
    }
    if req.method() != Method::POST {
        return Ok(failure(
            id,
            (StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed"),
        ));
    }
    let (parts, body) = req.into_parts();
    let raw = token(&parts.headers).ok_or(Error::Unauthenticated)?;
    if !one(&parts.headers, "content-type").is_some_and(json_type)
        || parts.headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(Error::Invalid);
    }
    if matches!(route, "unknown" | "readyz" | "healthz") {
        return Err(Error::NotFound);
    }
    if route == "mcp" && parts.headers.contains_key(header::ORIGIN) {
        return Err(Error::Forbidden);
    }
    let canonical = one(&parts.headers, wire::WIRE) == Some(wire::CANONICAL);
    let bytes = timeout(Duration::from_secs(10), to_bytes(body, wire::MAX_BODY))
        .await
        .map_err(|_| Error::Invalid)?
        .map_err(|_| Error::Invalid)?;
    if route == "mcp" {
        return match timeout(
            Duration::from_secs(65),
            crate::mcp::http(service, raw, &bytes, &parts.headers, telemetry),
        )
        .await
        {
            Ok(reply) => reply,
            Err(_) => Ok(failure(
                id,
                (StatusCode::SERVICE_UNAVAILABLE, "deadline_exceeded"),
            )),
        };
    }
    let input = wire::request(route, wire::decode(&bytes)?)?;
    if route == "contexts/changes" && one(&parts.headers, "accept") == Some("text/event-stream") {
        return crate::mcp::inspector_stream(service, raw, &input, telemetry).await;
    }
    let out = match timeout(Duration::from_secs(65), service.call(raw, route, input)).await {
        Ok(value) => value?,
        Err(_) => {
            return Ok(failure(
                id,
                (StatusCode::SERVICE_UNAVAILABLE, "deadline_exceeded"),
            ));
        }
    };
    if canonical {
        Ok(([(wire::WIRE, wire::CANONICAL)], Json(out)).into_response())
    } else {
        Ok(Json(wire::translate(route, out, false)?).into_response())
    }
}

pub(super) async fn handle(
    State((service, telemetry)): State<(Service, Telemetry)>,
    req: Request,
) -> Response {
    let asset = crate::inspector::asset(req.uri().path());
    let route = match req.uri().path() {
        _ if asset.is_some() => "inspector",
        "/mcp" => "mcp",
        "/auth/options" => "auth/options",
        "/auth/exchange" => "auth/exchange",
        "/healthz" => "healthz",
        "/readyz" => "readyz",
        raw => raw
            .strip_prefix("/v1/")
            .and_then(wire::route)
            .unwrap_or("unknown"),
    };
    let method = match *req.method() {
        Method::GET => "GET",
        Method::POST => "POST",
        _ => "other",
    };
    let request = telemetry.start(route, method, rand::random());
    let id = &request.id;
    let mut response = match asset {
        Some(asset) if req.uri().query().is_none() => asset.respond(req.method()),
        _ => process(&service, route, req, id, &telemetry)
            .await
            .unwrap_or_else(|e| failure(id, classification(e))),
    };
    let updates = route == "contexts/get" && response.status().is_success();
    let headers = response.headers_mut();
    if updates {
        headers.insert("x-comitia-updates", "sse".parse().unwrap());
    }
    headers.insert("x-request-id", id.parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    // One exchange per socket keeps the absolute connection deadline from
    // interrupting a second long poll after an earlier request.
    headers.insert(header::CONNECTION, "close".parse().unwrap());
    request.finish(response.status().as_u16());
    response
}
