# @llmtrack/server

## 0.6.0

### Minor Changes

- [`bb648d3`](https://github.com/rustrak/llmtrack/commit/bb648d38e1e5d45cd0f3f47e8231f1fedf197043) Thanks [@AbianS](https://github.com/AbianS)! - llmtrack now proxies decision models: `/v1/decisions` (OpenAI's Decisions API) and `/v1/systemone` (the same idea in the shape Jev and Clef use), with the same keys, budgets, routing and spend tracking as every other endpoint. Requests and answers pass through as they are, so each model answers the shape its provider serves. `/v1/rerank` (Cohere, Jina, vLLM) is served too; reranks billed per search rather than by tokens are recorded at $0. Models have a type (chat, embeddings, decisions, rerank, images…), read from the price list or set by hand: "Test connect" sends a request that fits it, which for an image model draws one image at its price, and the Playground lists only models that chat. The router can also keep each conversation on the deployment that answered its last turn, where the prompt may still be cached; if that one is failing, another takes over. It is off by default, in Router settings, and recognises a conversation by its messages or by a session id, such as those Claude Code, Codex and opencode send (@sempervictus). With or without it, a Responses API request with `previous_response_id` now goes to the deployment that made that response. Cache writes reported by OpenAI are now billed at their own rate. The bundled price list is refreshed.

## 0.5.0

### Minor Changes

- [`fc53059`](https://github.com/rustrak/llmtrack/commit/fc530593b2432e820a5562d04284a9ba1180d39c) Thanks [@AbianS](https://github.com/AbianS)! - Usage has a Performance tab: latency, time to first token, tokens per second and concurrency for the last minutes or any period of up to 24 hours, in steps as fine as one second. Drag over a chart to zoom in, then open those same requests in the log. The same report is at `GET /api/usage/performance`. Time to first token is measured on streamed replies from this version on, so earlier requests have none. Every list, Usage and Logs now share one query bar with a button per filter under it, and custom periods take an exact start and end. A chart with a single day of data now shows it as a dot instead of looking empty. Kubernetes manifests for running llmtrack with PostgreSQL are in `deploy/k8s` (@Lissnikk). Dependencies with security advisories are updated, among them actix-web, SQLite and serde_json. The bundled price list is refreshed.

## 0.4.0

### Minor Changes

- [`56a37d0`](https://github.com/rustrak/llmtrack/commit/56a37d0b4a21c462429936f5531c5558e1b74349) Thanks [@AbianS](https://github.com/AbianS)! - The dashboard adopts Rustrak's design system: a new app shell with sidebar, topbar and breadcrumbs, Inter and Geist Mono with Hugeicons, a restyled login, and every screen rebuilt on the shared tokens. Settings get their own sidebar mode; Appearance becomes Preferences (language, time zone, currency, theme), with old `/settings/appearance` links redirecting, and changing your password moves to a dialog in Profile. List pages gain a query bar beside the filter pills, including "is not" filters. The bundled price list is refreshed.

## 0.3.0

### Minor Changes

- [`15a78de`](https://github.com/rustrak/llmtrack/commit/15a78de8d3aff4a1e799e07d4befa78c30394b98) Thanks [@AbianS](https://github.com/AbianS)! - llmtrack now has an MCP server at `/mcp`, off until an admin turns it on in Settings → AI assistants. Assistants such as Claude Code or claude.ai connect by signing in to llmtrack (OAuth, with a consent page), which needs the public URL set in Settings; each user sees and disconnects their connected assistants on the same page. Through it an assistant reads and creates teams, keys, models, people, labels and invitations with its user's permissions, answers spend questions, filters the request log, reads a request's full conversation, and searches names and conversations in one call. Stored request and response bodies are now indexed for full-text search, so the Logs page and the API (`/api/logs?text=`) find requests by the words said in them. Usage, logs and the PDF and Excel reports filter by several teams, keys, models, people, labels, customers and tags at once, and any of them can be left out instead, such as a team without one of its keys. The dashboard's filters can now select several values and switch between including and excluding them. Dependencies with security advisories are updated. The bundled price list is refreshed.

## 0.2.1

### Patch Changes

- [`5c64c07`](https://github.com/rustrak/llmtrack/commit/5c64c07269a8b7615464d1bdf18bc648ebf6d962) Thanks [@AbianS](https://github.com/AbianS)! - Keys can now keep request and response bodies, off by default. Turn it on per key and set how many days to keep them (empty keeps them until deleted); streamed replies are folded into one, inline images and files are stored as their size only, and an hourly task purges expired bodies and those of deleted keys. Bodies live apart from usage and billing. In the dashboard, Logs shows each request's content and exports the filtered requests as JSON Lines, either every field with both bodies or as an OpenAI chat dataset for fine-tuning and evals. The bundled price list is refreshed.

## 0.2.0

### Minor Changes

- [`55b820d`](https://github.com/rustrak/llmtrack/commit/55b820d8e7585ee80fbea47cbb986dcb9a251d24) Thanks [@AbianS](https://github.com/AbianS)! - Add customizable PDF and Excel usage reports. Add labels for virtual keys and filter usage and exported reports by label.

## 0.1.0

### Minor Changes

- [`416c5d6`](https://github.com/rustrak/llmtrack/commit/416c5d6e7c9601f8efb8ace3b970b2c15a0da38e) Thanks [@AbianS](https://github.com/AbianS)! - First public release of llmtrack: a self-hosted LLM gateway in one Rust binary. OpenAI and Anthropic APIs in front of OpenAI, Azure, Anthropic, Gemini, Groq, Mistral, DeepSeek, OpenRouter, Together, Ollama and any OpenAI-compatible server; a router with weighted deployments, retries, cooldowns and fallbacks; teams, people and virtual keys with budgets, rate limits and model access; spend per request, team, key, person, customer and tag, priced from a daily-synced price list or a model's own rates; a management API and a dashboard in English and Spanish; SQLite or PostgreSQL.
