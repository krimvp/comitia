// What the serving commands (serve, mcp, mcp-http) share: shutdown on a
// signal, the long-poll drain, HTTP server timeouts and serve's listener.

package main

import (
	"context"
	"log"
	"net"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/krimvp/comitia/internal/httpserve"
	"github.com/krimvp/comitia/pkg/comitia"
)

// serveTimeouts bound unauthenticated slow clients. Writes may outlast the
// longest messages/wait long poll; reads end once the body is consumed.
var serveTimeouts = struct{ header, read, write, idle time.Duration }{10 * time.Second, 30 * time.Second, comitia.MaxMessageWait + time.Minute, 120 * time.Second}

// serveShutdownTimeout bounds how long in-flight requests may finish after
// cancellation; long polls are drained by onShutdown rather than waited out.
const serveShutdownTimeout = 10 * time.Second

func serveListener(ctx context.Context, listener net.Listener, handler http.Handler, onShutdown ...func()) error {
	server := &http.Server{
		Handler:           handler,
		ReadHeaderTimeout: serveTimeouts.header,
		ReadTimeout:       serveTimeouts.read,
		WriteTimeout:      serveTimeouts.write,
		IdleTimeout:       serveTimeouts.idle,
		MaxHeaderBytes:    16 << 10,
	}
	for _, f := range onShutdown {
		server.RegisterOnShutdown(f)
	}
	shutdownErr, err := httpserve.Serve(ctx, server, func() error { return server.Serve(listener) }, serveShutdownTimeout)
	if shutdownErr != nil {
		log.Printf("comitia serve shutdown: %v", shutdownErr)
	}
	return err
}

// serveSignals cancels on SIGINT or SIGTERM so a service drains long polls,
// shuts down and closes storage before exiting successfully.
func serveSignals(ctx context.Context, cmd string) (context.Context, context.CancelFunc) {
	ctx, cancel := context.WithCancel(ctx)
	signals := make(chan os.Signal, 1)
	signal.Notify(signals, os.Interrupt, syscall.SIGTERM)
	go func() {
		select {
		case s := <-signals:
			log.Printf("comitia %s stopping signal=%s", cmd, s)
			cancel()
		case <-ctx.Done():
		}
	}()
	return ctx, func() { signal.Stop(signals); cancel() }
}

// endWaits returns the API's long-poll drain, or a no-op.
func endWaits(api comitia.API) func() {
	if d, ok := api.(interface{ EndWaits() }); ok {
		return d.EndWaits
	}
	return func() {}
}

// Both CLI servers use plaintext HTTP. Require a deliberate opt-in for
// listeners outside loopback (for example a private container network).
func checkListen(address string) error {
	host, _, err := net.SplitHostPort(address)
	if err != nil {
		return err
	}
	if !loopback(host) && os.Getenv("COMITIA_ALLOW_INSECURE_HTTP") != "true" {
		return comitia.Invalidf("plaintext listeners require loopback; terminate TLS at a local proxy or explicitly set COMITIA_ALLOW_INSECURE_HTTP=true on a protected network")
	}
	return nil
}

func loopback(host string) bool { return host == "localhost" || net.ParseIP(host).IsLoopback() }
