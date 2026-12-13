# Monitor Comitia

These examples assume one cluster, release `pilot`, namespace `coordination`
and a Prometheus data source. Copy the files before changing selectors.

1. Enable the [Helm collector settings](../helm/README.md#traffic-and-telemetry).
   Send OTLP metrics through your collector to Prometheus. Preserve
   `service.instance.id` as a distinct `instance` for each process.
2. Check the [Prometheus OTLP mapping](https://prometheus.io/docs/guides/opentelemetry/).
   The [daemon](../../../crates/comitia-telemetry/src/lib.rs) emits
   `http.server.request.duration` in seconds. Expect a classic histogram with
   `http_server_request_duration_seconds_count{job="comitia"}`,
   `comitia_operation` and `http_response_status_code`. If several releases
   share Prometheus, scope every query to the right cluster and service.
3. Scrape [kube-state-metrics](https://github.com/kubernetes/kube-state-metrics).
   Match the Deployment name, pod pattern and CronJob name to the rendered
   chart. Long release names produce a shorter backup name.
4. Import [dashboard.json](dashboard.json) in Grafana. Select your Prometheus
   data source. Add [alerts.yml](alerts.yml) to Prometheus `rule_files`.
   Add [backup.yml](backup.yml) only for the [daily backup](../helm/README.md#scheduled-backups).
   Reload Prometheus and route alerts through Alertmanager.

## Check the signals

Open the inspector and load a conversation. Within a few collection intervals
you should see traffic, probe activity and available replicas. No data for
backup age means no recorded success. The 26-hour alert counts from creation
until the first success. Adjust it for your schedule. A successful job still
needs a [restore test](../../../crates/comitia-postgres/RECOVERY.md).

Tune the error and latency thresholds against your traffic. Mean latency
excludes long polls, MCP, browser sign-in, probes and static assets. The
daemon cannot count requests the proxy rejects. Monitor the gateway separately.

From this directory, exercise failures with synthetic metrics before rollout.

```sh
promtool check rules alerts.yml backup.yml
promtool test rules rules.test.yml
```
