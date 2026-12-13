//! Daemon-owned OTLP/HTTP exporters. No global subscriber, request headers,
//! body values, path variables or caller-supplied trace parents enter the SDK.
use opentelemetry::{
    Context, KeyValue,
    metrics::{Histogram, MeterProvider as _},
    trace::{Span as _, SpanKind, Status, Tracer as _, TracerProvider as _},
};
use opentelemetry_otlp::{MetricExporter, SpanExporter, WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::{
    Resource,
    metrics::SdkMeterProvider,
    trace::{SdkTracerProvider, Span},
};
use reqwest::{Url, blocking::Client, redirect};
use serde_json::json;
use std::{
    env,
    net::IpAddr,
    time::{Duration, Instant},
};

const BAD_CONFIG: &str = "invalid OTLP configuration";
const BAD_URL: &str =
    "OTLP requires HTTPS or loopback IP HTTP without credentials, query or fragment";
const COMPONENT: &str = "comitia-http";
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default, Clone)]
pub struct Telemetry {
    traces: Option<SdkTracerProvider>,
    metrics: Option<(SdkMeterProvider, Histogram<f64>)>,
}

fn endpoint(
    base: Option<&str>,
    specific: Option<&str>,
    signal: &str,
) -> Result<Option<Url>, &'static str> {
    let Some(value) = specific.or(base) else {
        return Ok(None);
    };
    let mut url = Url::parse(value).map_err(|_| BAD_URL)?;
    let host = url.host_str().ok_or(BAD_URL)?;
    let local = host
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.is_loopback());
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || value.chars().any(char::is_whitespace)
        || (url.scheme() != "https" && !(url.scheme() == "http" && local))
    {
        return Err(BAD_URL);
    }
    if specific.is_none() {
        url.path_segments_mut()
            .map_err(|_| BAD_URL)?
            .pop_if_empty()
            .push("v1")
            .push(signal);
    }
    Ok(Some(url))
}

fn setting(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

impl Telemetry {
    pub async fn from_env() -> Result<Self, &'static str> {
        if setting("OTEL_SDK_DISABLED").is_some_and(|s| s.eq_ignore_ascii_case("true")) {
            return Ok(Self::default());
        }
        let base = setting("OTEL_EXPORTER_OTLP_ENDPOINT");
        let traces = match setting("OTEL_TRACES_EXPORTER").as_deref() {
            Some("none") => None,
            Some("otlp") | None => endpoint(
                base.as_deref(),
                setting("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT").as_deref(),
                "traces",
            )?,
            _ => return Err(BAD_CONFIG),
        };
        let metrics = match setting("OTEL_METRICS_EXPORTER").as_deref() {
            Some("none") => None,
            Some("otlp") => endpoint(
                base.as_deref(),
                setting("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT").as_deref(),
                "metrics",
            )?,
            None => endpoint(
                None,
                setting("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT").as_deref(),
                "metrics",
            )?,
            _ => return Err(BAD_CONFIG),
        };
        if traces.is_none() && metrics.is_none() {
            return Ok(Self::default());
        }
        let service = setting("OTEL_SERVICE_NAME").unwrap_or_else(|| "comitia".into());
        tokio::task::spawn_blocking(move || Self::build(service, traces, metrics))
            .await
            .map_err(|_| BAD_CONFIG)?
    }

    // Batch workers own a blocking client. Construct and drain it off the
    // async executor, with explicit redirect, proxy and timeout policies.
    fn build(
        service: String,
        traces: Option<Url>,
        metrics: Option<Url>,
    ) -> Result<Self, &'static str> {
        let resource = Resource::builder_empty()
            .with_service_name(service)
            .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")))
            .with_attribute(KeyValue::new(
                "service.instance.id",
                format!("{:032x}", rand::random::<u128>()),
            ))
            .build();
        let http = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| BAD_CONFIG)?;
        let traces = if let Some(url) = traces {
            let exporter = SpanExporter::builder()
                .with_http()
                .with_http_client(http.clone())
                .with_endpoint(url.as_str())
                .with_timeout(TIMEOUT)
                .build()
                .map_err(|_| BAD_CONFIG)?;
            Some(
                SdkTracerProvider::builder()
                    .with_resource(resource.clone())
                    .with_batch_exporter(exporter)
                    .build(),
            )
        } else {
            None
        };
        let metrics = if let Some(url) = metrics {
            let exporter = MetricExporter::builder()
                .with_http()
                .with_http_client(http)
                .with_endpoint(url.as_str())
                .with_timeout(TIMEOUT)
                .build()
                .map_err(|_| BAD_CONFIG)?;
            let provider = SdkMeterProvider::builder()
                .with_resource(resource)
                .with_periodic_exporter(exporter)
                .build();
            let duration = provider
                .meter(COMPONENT)
                .f64_histogram("http.server.request.duration")
                .with_unit("s")
                .build();
            Some((provider, duration))
        } else {
            None
        };
        Ok(Self { traces, metrics })
    }

    pub async fn shutdown(self) {
        let result = tokio::task::spawn_blocking(move || {
            let budget = Duration::from_millis(2500);
            let traces_ok = self
                .traces
                .is_none_or(|provider| provider.shutdown_with_timeout(budget).is_ok());
            let metrics_ok = self
                .metrics
                .is_none_or(|(provider, _)| provider.shutdown_with_timeout(budget).is_ok());
            traces_ok && metrics_ok
        })
        .await;
        if !matches!(result, Ok(true)) {
            eprintln!("OTLP shutdown incomplete");
        }
    }

    /// The caller must pass allowlisted operation and method labels.
    pub fn start(
        &self,
        operation: &'static str,
        method: &'static str,
        request_id: u128,
    ) -> Request {
        let id = format!("{request_id:032x}");
        let span = self.traces.as_ref().map(|provider| {
            let tracer = provider.tracer(COMPONENT);
            tracer
                .span_builder(operation)
                .with_kind(SpanKind::Server)
                .with_attributes([KeyValue::new("comitia.request_id", id.clone())])
                .start_with_context(&tracer, &Context::new())
        });
        Request {
            id,
            started: Instant::now(),
            operation,
            method,
            span,
            histogram: self.metrics.as_ref().map(|(_, duration)| duration.clone()),
        }
    }
}

pub struct Request {
    pub id: String,
    started: Instant,
    operation: &'static str,
    method: &'static str,
    span: Option<Span>,
    histogram: Option<Histogram<f64>>,
}

impl Request {
    pub fn finish(self, status: u16) {
        let elapsed = self.started.elapsed();
        let attributes = [
            KeyValue::new("http.request.method", self.method),
            KeyValue::new("http.response.status_code", i64::from(status)),
            KeyValue::new("comitia.operation", self.operation),
        ];
        if let Some(duration) = self.histogram {
            duration.record(elapsed.as_secs_f64(), &attributes);
        }
        let mut event = json!({"event":"request","request_id":self.id,"method":self.method,
            "operation":self.operation,"status":status,"duration_ms":elapsed.as_millis()});
        if let Some(mut span) = self.span {
            span.set_attributes(attributes);
            if status >= 500 {
                span.set_status(Status::error("server error"));
            }
            let context = span.span_context();
            if context.is_valid() {
                event["trace_id"] = json!(context.trace_id().to_string());
                event["span_id"] = json!(context.span_id().to_string());
            }
            span.end();
        }
        eprintln!("{event}");
    }
}

/// Only fixed metric names. Never label these with credentials or resource IDs.
pub struct Subscription {
    active: opentelemetry::metrics::UpDownCounter<i64>,
    delay: Histogram<f64>,
    coalesced: opentelemetry::metrics::Counter<u64>,
}

impl Telemetry {
    pub fn subscription(&self, reconnect: bool) -> Option<Subscription> {
        let meter = self.metrics.as_ref()?.0.meter(COMPONENT);
        let active = meter
            .i64_up_down_counter("comitia.subscription.active")
            .build();
        active.add(1, &[]);
        if reconnect {
            meter
                .u64_counter("comitia.subscription.reconnects")
                .build()
                .add(1, &[]);
        }
        Some(Subscription {
            active,
            delay: meter
                .f64_histogram("comitia.subscription.dispatch.duration")
                .with_unit("s")
                .build(),
            coalesced: meter.u64_counter("comitia.subscription.coalesced").build(),
        })
    }

    pub fn refused_subscription(&self) {
        if let Some((provider, _)) = &self.metrics {
            provider
                .meter(COMPONENT)
                .u64_counter("comitia.subscription.refused")
                .build()
                .add(1, &[]);
        }
    }
}

impl Subscription {
    pub fn dispatched(&self, delay: Duration, skipped: u64) {
        self.delay.record(delay.as_secs_f64(), &[]);
        self.coalesced.add(skipped, &[]);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.active.add(-1, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Bytes,
        http::{HeaderMap, Uri},
    };
    use tokio::{net::TcpListener, sync::mpsc};

    #[test]
    fn restrict_destinations_and_preserve_explicit_paths() {
        for raw in [
            "http://collector.test",
            "http://localhost",
            "https://u:pw@collector.test",
            "https://collector.test?a",
            "https://collector.test/#b",
        ] {
            assert_eq!(endpoint(Some(raw), None, "traces").unwrap_err(), BAD_URL);
        }
        let base = Some("http://127.0.0.1:4318/prefix/");
        assert_eq!(
            endpoint(base, None, "traces").unwrap().unwrap().as_str(),
            "http://127.0.0.1:4318/prefix/v1/traces"
        );
        assert_eq!(
            endpoint(base, Some("https://collector.test/custom"), "traces")
                .unwrap()
                .unwrap()
                .as_str(),
            "https://collector.test/custom"
        );
    }

    #[tokio::test]
    async fn shutdown_exports_server_span_and_low_cardinality_histogram_over_http() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let routes = Router::new().fallback(
            move |uri: Uri, headers: HeaderMap, bytes: Bytes| async move {
                assert_eq!(headers["content-type"], "application/x-protobuf");
                sender.send((uri.path().to_owned(), bytes)).unwrap();
                ""
            },
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let telemetry = tokio::task::spawn_blocking(move || {
            Telemetry::build(
                "comitia-test".into(),
                endpoint(Some(&base), None, "traces").unwrap(),
                endpoint(Some(&base), None, "metrics").unwrap(),
            )
        })
        .await
        .unwrap()
        .unwrap();
        let request = telemetry.start("contexts/list", "POST", 42);
        let id = request.id.clone();
        request.finish(200);
        telemetry.shutdown().await;
        let mut routes = Vec::new();
        while let Ok((path, body)) = receiver.try_recv() {
            let encoded = String::from_utf8_lossy(&body);
            assert!(encoded.contains("comitia-test"));
            assert!(encoded.contains("contexts/list"));
            assert!(encoded.contains("http.response.status_code"));
            if path == "/v1/traces" {
                assert!(encoded.contains(&id));
            } else {
                assert!(encoded.contains("http.server.request.duration"));
                assert!(!encoded.contains(&id));
            }
            routes.push(path);
        }
        task.abort();
        routes.sort();
        assert_eq!(routes, ["/v1/metrics", "/v1/traces"]);
    }
}
