package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/krimvp/comitia/internal/httpserve"
	"go.opentelemetry.io/otel/codes"
	sdktrace "go.opentelemetry.io/otel/sdk/trace"
	"go.opentelemetry.io/otel/sdk/trace/tracetest"
)

func TestTraceExportAndLogCorrelation(t *testing.T) {
	for _, key := range []string{"OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "OTEL_EXPORTER_OTLP_TRACES_HEADERS", "OTEL_EXPORTER_OTLP_HEADERS", "OTEL_EXPORTER_OTLP_COMPRESSION", "OTEL_EXPORTER_OTLP_TRACES_COMPRESSION", "OTEL_TRACES_EXPORTER", "OTEL_SDK_DISABLED"} {
		t.Setenv(key, "")
	}
	t.Setenv("OTEL_TRACES_SAMPLER", "always_on")
	output := captureDaemonLog(t)
	received := make(chan string, 2)
	collector := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/traces" || r.Header.Get("Content-Type") != "application/x-protobuf" {
			t.Error("wrong protocol or endpoint")
		}
		body, _ := io.ReadAll(r.Body)
		received <- string(body)
		w.Header().Set("Content-Type", "application/x-protobuf")
		w.WriteHeader(200)
	}))
	defer collector.Close()
	t.Setenv("OTEL_EXPORTER_OTLP_ENDPOINT", collector.URL)
	for _, transport := range []string{"serve", "mcp-http"} {
		output.Reset()
		actor := strings.Repeat("a", 32)
		handler, stop, err := httpHandler(context.Background(), http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			httpserve.RecordChange(r.Context(), actor, "target-secret", "", "")
			w.WriteHeader(201)
		}), transport, true)
		if err != nil {
			t.Fatal(err)
		}
		path, route := "/v1/contexts/assign?query-secret", "/v1/assign_role"
		if transport == "mcp-http" {
			path, route = "/mcp/path-secret", "/mcp"
		}
		req := httptest.NewRequest("POST", path, strings.NewReader("body-secret"))
		req.Header.Set("Authorization", "Bearer header-secret")
		req.Header.Set("Baggage", "name=private-secret")
		handler.ServeHTTP(httptest.NewRecorder(), req)
		stop()
		var event map[string]any
		if err := json.Unmarshal(output.Bytes(), &event); err != nil || event["actor_session_id"] != actor || event["trace_id"] == nil || event["route"] != route || strings.Contains(output.String(), "secret") {
			t.Fatalf("invalid or unsafe log %s", output)
		}
		select {
		case raw := <-received:
			if strings.Contains(raw, "secret") || strings.Contains(raw, actor) || !strings.Contains(raw, route) || !strings.Contains(raw, event["request_id"].(string)) {
				t.Error("unsafe or incomplete trace")
			}
		default:
			t.Fatal("shutdown did not flush trace")
		}
	}
}

func TestUnsafeTraceEndpoint(t *testing.T) {
	t.Setenv("OTEL_SDK_DISABLED", "false")
	t.Setenv("OTEL_TRACES_EXPORTER", "otlp")
	for _, endpoint := range []string{"http://collector.example", "https://secret@collector.example", "https://collector.example?secret", "invalid"} {
		t.Setenv("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", endpoint)
		if _, err := traceProvider(context.Background()); err == nil || strings.Contains(err.Error(), "secret") {
			t.Fatal("unsafe endpoint accepted or logged")
		}
	}
}

func TestHeaderOnlyMCP(t *testing.T) {
	for _, path := range []string{"/mcp/token", "/mcp-other", "/mcp//token"} {
		w := httptest.NewRecorder()
		headerOnly(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { t.Fatal("path reached MCP") })).ServeHTTP(w, httptest.NewRequest("POST", path, nil))
		if w.Code != 404 {
			t.Fatal(w.Code)
		}
	}
}

func TestPlaintextTransportOptIn(t *testing.T) {
	for _, setting := range []string{"", "false", "bad", "true"} {
		t.Setenv("COMITIA_ALLOW_INSECURE_HTTP", setting)
		for _, addr := range []string{":8080", "0.0.0.0:8080", "[::]:8080", "192.0.2.1:8080", "localhost.example:8080"} {
			if (checkListen(addr) == nil) != (setting == "true") {
				t.Fatalf("listen %s setting %q", addr, setting)
			}
		}
		for _, addr := range []string{"127.0.0.1:8080", "[::1]:8080", "localhost:8080"} {
			if err := checkListen(addr); err != nil {
				t.Fatal(err)
			}
		}
		for _, url := range []string{"http://example.org", "https://example.org", "http://127.0.0.1"} {
			_, close, err := open(config{serverURL: url})
			close()
			if (err == nil) != (setting == "true" || url != "http://example.org") {
				t.Fatalf("client %s setting %q: %v", url, setting, err)
			}
		}
	}
}

func TestPanicDoesNotExportPrivateData(t *testing.T) {
	output := captureDaemonLog(t)
	recorder := tracetest.NewSpanRecorder()
	provider := sdktrace.NewTracerProvider(sdktrace.WithSpanProcessor(recorder))
	defer provider.Shutdown(context.Background())
	handler := observeHTTP(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {
		panic("private-secret")
	}), "serve", nil, provider.Tracer("test"))
	var recovered any
	func() {
		defer func() { recovered = recover() }()
		handler.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest("GET", "/ui/", nil))
	}()
	spans := recorder.Ended()
	if len(spans) != 1 || len(spans[0].Events()) != 0 || spans[0].Status().Code != codes.Error || recovered != http.ErrAbortHandler || strings.Contains(output.String(), "secret") {
		t.Fatal("panic details must not reach trace events or the HTTP server's panic logger")
	}
}
