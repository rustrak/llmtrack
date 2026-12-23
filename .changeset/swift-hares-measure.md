---
"@llmtrack/server": "minor"
---

Usage has a Performance tab: latency, time to first token, tokens per second and concurrency for the last minutes or any period of up to 24 hours, in steps as fine as one second. Drag over a chart to zoom in, then open those same requests in the log. The same report is at `GET /api/usage/performance`. Time to first token is measured on streamed replies from this version on, so earlier requests have none. Every list, Usage and Logs now share one query bar with a button per filter under it, and custom periods take an exact start and end. A chart with a single day of data now shows it as a dot instead of looking empty. Kubernetes manifests for running llmtrack with PostgreSQL are in `deploy/k8s` (@Lissnikk). Dependencies with security advisories are updated, among them actix-web, SQLite and serde_json. The bundled price list is refreshed.
