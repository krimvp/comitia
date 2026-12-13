package main

import (
	"context"
	"encoding/hex"
	"log"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"strings"
	"time"

	"github.com/krimvp/comitia/internal/httpserve"
	"github.com/krimvp/comitia/pkg/comitia"
	"go.opentelemetry.io/otel"
	"go.opentelemetry.io/otel/attribute"
	"go.opentelemetry.io/otel/codes"
	"go.opentelemetry.io/otel/exporters/otlp/otlptrace/otlptracehttp"
	"go.opentelemetry.io/otel/sdk/resource"
	sdktrace "go.opentelemetry.io/otel/sdk/trace"
	"go.opentelemetry.io/otel/trace"
)

// The daemon owns the provider. Embedded users keep their own instrumentation.
func traceProvider(ctx context.Context) (*sdktrace.TracerProvider, error) {
	endpoint := env("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", os.Getenv("OTEL_EXPORTER_OTLP_ENDPOINT"))
	if endpoint == "" || strings.EqualFold(os.Getenv("OTEL_SDK_DISABLED"), "true") || os.Getenv("OTEL_TRACES_EXPORTER") == "none" {
		return nil, nil
	}
	u, err := url.Parse(endpoint)
	if err != nil || u.Hostname() == "" || u.User != nil || u.RawQuery != "" || u.Fragment != "" || (u.Scheme != "https" && !(u.Scheme == "http" && loopback(u.Hostname()))) {
		return nil, comitia.Invalidf("OTLP endpoint requires HTTPS or loopback HTTP without userinfo, query or fragment")
	}
	// Exporter errors can include collector replies, headers or URLs.
	otel.SetErrorHandler(otel.ErrorHandlerFunc(func(error) { log.Print("comitia trace export or configuration error") }))
	// Pin the validated scheme even if generic OTLP settings request plaintext.
	if os.Getenv("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT") == "" {
		u = u.JoinPath("v1/traces")
	} else if u.Path == "" {
		u.Path = "/"
	}
	exporter, err := otlptracehttp.New(ctx, otlptracehttp.WithEndpointURL(u.String()))
	if err != nil {
		return nil, comitia.Invalidf("cannot initialize OTLP HTTP exporter")
	}
	res := resource.NewSchemaless(attribute.String("service.name", env("OTEL_SERVICE_NAME", "comitia")), attribute.String("service.version", comitia.BuildVersion()))
	return sdktrace.NewTracerProvider(sdktrace.WithResource(res), sdktrace.WithBatcher(exporter)), nil
}

func httpHandler(ctx context.Context, next http.Handler, transport string, logRequests bool) (http.Handler, func(), error) {
	provider, err := traceProvider(ctx)
	if err != nil {
		return nil, nil, err
	}
	shutdown := func() {
		if provider == nil {
			return
		}
		drain, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if provider.Shutdown(drain) != nil {
			log.Print("comitia trace shutdown incomplete")
		}
	}
	var tracer trace.Tracer
	if provider != nil {
		tracer = provider.Tracer("github.com/krimvp/comitia")
	}
	var logger *slog.Logger
	if logRequests {
		logger = slog.New(slog.NewJSONHandler(log.Writer(), nil))
	}
	return observeHTTP(next, transport, logger, tracer), shutdown, nil
}

func safeRoute(transport, path string) string {
	if transport == "mcp-http" {
		return "/mcp"
	}
	if route, ok := strings.CutPrefix(path, "/v1/"); ok {
		if op := comitia.SafeOperation(route); op != "unknown" {
			return "/v1/" + op
		}
	}
	if strings.HasPrefix(path, "/ui/") {
		return "/ui/"
	}
	return "unknown"
}

// Keep request data out of both signals. Start a fresh trace at the trust
// boundary; no propagation of untrusted baggage, sampling flags or trace IDs.
func observeHTTP(next http.Handler, transport string, logger *slog.Logger, tracer trace.Tracer) http.Handler {
	logged := httpserve.Logged(next, func(q httpserve.Request) {
		route := safeRoute(transport, q.R.URL.Path)
		id := q.Header.Get("X-Request-ID")
		if b, err := hex.DecodeString(id); err != nil || len(b) != 16 {
			id = "unknown"
		}
		span := trace.SpanFromContext(q.R.Context())
		if tracer != nil {
			span.SetAttributes(attribute.String("http.request.method", q.Method), attribute.Int("http.response.status_code", q.Status), attribute.String("comitia.request_id", id))
			if q.Status >= 500 {
				span.SetStatus(codes.Error, "")
			}
		}
		if logger != nil {
			fields := []any{"transport", transport, "method", q.Method, "route", route, "status", q.Status, "duration_ms", q.Elapsed.Milliseconds(), "request_id", id}
			if sc := span.SpanContext(); sc.IsValid() {
				fields = append(fields, "trace_id", sc.TraceID().String(), "span_id", sc.SpanID().String())
			}
			if q.Status >= 200 && q.Status < 300 {
				fields = append(fields, httpserve.ChangeFields(q.R.Context())...)
			}
			logger.Info("http_request", fields...)
		}
	})
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Request-ID", comitia.NewRequestID())
		ctx := r.Context()
		if logger != nil {
			ctx = httpserve.WithChange(ctx)
		}
		// A directly deferred SDK End captures the panic value as an
		// exception event. net/http also logs panics other than ErrAbortHandler.
		// Abort partial responses without forwarding the value to either.
		var span trace.Span
		defer func() {
			failure := recover()
			if span != nil {
				if failure != nil {
					span.SetStatus(codes.Error, "")
				}
				span.End()
			}
			if failure != nil {
				if failure != http.ErrAbortHandler {
					log.Printf("comitia handler panic transport=%s route=%s", transport, safeRoute(transport, r.URL.Path))
				}
				panic(http.ErrAbortHandler)
			}
		}()
		if tracer != nil {
			route := safeRoute(transport, r.URL.Path)
			ctx, span = tracer.Start(ctx, route, trace.WithNewRoot(), trace.WithSpanKind(trace.SpanKindServer), trace.WithAttributes(attribute.String("comitia.operation", route)))
		}
		logged.ServeHTTP(w, r.WithContext(ctx))
	})
}
