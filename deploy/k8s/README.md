# Kubernetes Deployment for LLMTrack

Production-ready manifests for deploying LLMTrack with external PostgreSQL (tested with CloudNativePG).

## Prerequisites

- Kubernetes cluster (tested on K3s 1.28+ with ARM64 nodes)
- External PostgreSQL instance (CloudNativePG recommended)
  - ⚠️ CNPG doesn't support external init scripts. Database and user must be created manually via `psql` in the primary pod. See `llmtrack-db-setup.sql` for the exact commands.
- nginx ingress controller + cert-manager
- `kubectl` configured

## Files

- `manifests.yaml` — Namespace, Service, Deployment, Ingress
- `secrets.yaml` — Secret template (replace placeholders before applying)
- `values.yaml` — Helm values reference (no official chart, for documentation)
- `llmtrack-db-setup.sql` — Optional: database initialization script (run manually for CNPG)

## Quick Start

### 0. Create database (CNPG only)

If you're using CloudNativePG, you can't use init scripts. Connect to the primary pod and run the SQL manually:

```bash
# Find the primary pod
kubectl get pods -n postgres -l cnpg.io/cluster=stoned-postgres-cnpg,role=primary

# Connect to the pod
kubectl exec -it <primary-pod-name> -n postgres -- psql -U postgres

# Run the SQL from llmtrack-db-setup.sql
# (copy-paste commands one by one, replacing <YOUR_PASSWORD_HERE>)
```

For other PostgreSQL setups, you can run `llmtrack-db-setup.sql` directly.

### 1. Update secrets

Edit `secrets.yaml` and replace all placeholder values with base64-encoded strings:

```bash
# Generate secret key
echo -n "your-random-hex-32-chars" | base64

# Generate master key
echo -n "sk-your-base64-24-chars" | base64

# Generate superuser credentials
echo -n "admin@example.com:password" | base64

# Generate PostgreSQL URI (escape + as %2B in password)
echo -n "postgresql://user:pass@host:5432/llmtrack" | base64
```

### 2. Update domain

In `manifests.yaml`, replace all occurrences of `llm.example.com` with your domain.

### 3. Apply manifests

```bash
kubectl apply -f secrets.yaml
kubectl apply -f manifests.yaml
```

### 4. Verify

```bash
kubectl get pods -n llmtrack
kubectl logs -f deployment/llmtrack -n llmtrack
```

Access the dashboard at `https://llm.example.com`.

## Architecture Notes

- **PostgreSQL**: Uses external CNPG cluster (`postgres-cnpg` in `postgres` namespace)
- **Ingress**: nginx controller with cert-manager (letsencrypt-http01-prod)
- **Resources**: 128Mi-256Mi RAM, 100m-500m CPU (tested with ~500 requests/day)
- **Image**: `rustrak/llmtrack:postgres` (ARM64 compatible)

## Why PostgreSQL instead of SQLite?

SQLite works for single-node Docker, but in Kubernetes:
- Pods migrate between nodes, causing PVC reattachment issues
- SQLite doesn't handle concurrent writes well
- PostgreSQL is more reliable for production workloads

## Troubleshooting

### Pod won't start
Check logs: `kubectl logs -f deployment/llmtrack -n llmtrack`

Common issues:
- Invalid `SECRET_KEY` (must be 64+ hex chars)
- PostgreSQL connection failed (check `DATABASE_URL` in secrets)
- Domain mismatch in ingress

### 502 Bad Gateway
- Check if LLMTrack is listening on port 4000
- Verify ingress annotations match your cert-manager setup

## Credits

Based on [LLMTrack](https://github.com/rustrak/llmtrack) by @AbianS.
