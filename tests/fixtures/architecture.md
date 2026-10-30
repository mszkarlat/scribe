# harbor architecture

harbor is a fictional backup service for small teams, written for scribe's tests. It follows a common architecture-document shape: a C4 context and container view, component responsibilities, the data and protocol contracts, a state machine, and an ADR log. Change the system by adding an ADR, not by editing an old one.

Status: v0.3. Sections 3 to 8 describe running code; where the implementation moved away from an earlier decision, a later ADR says so and the section text matches it.

---

## 1. System context (C4 level 1)

```mermaid
C4Context
  title harbor system context
  Person(admin, "Team admin", "Configures sources, schedules and retention; restores files")
  Person(member, "Team member", "Browses snapshots and restores their own files")
  System(harbor, "harbor", "Schedules backups, stores deduplicated chunks, serves restores")
  System_Ext(store, "Object store", "S3-compatible bucket holding encrypted chunks")
  System_Ext(idp, "Identity provider", "OpenID Connect sign-in for the web console")
  System_Ext(mail, "Mail relay", "SMTP for failure and summary notices")
  System_Ext(hosts, "Source hosts", "Laptops and servers running the harbor agent")

  Rel(admin, harbor, "configures, restores", "HTTPS")
  Rel(member, harbor, "browses, restores", "HTTPS")
  Rel(harbor, store, "puts and gets chunks", "S3 API")
  Rel(harbor, idp, "verifies sign-ins", "OIDC")
  Rel(harbor, mail, "sends notices", "SMTP")
  Rel(hosts, harbor, "uploads chunk lists and new chunks", "HTTPS, mTLS")
```

---

## 2. Containers (C4 level 2)

```mermaid
C4Container
  title harbor containers
  Person(admin, "Team admin")
  Container_Boundary(core, "harbor (one Go module, three binaries)") {
    Container(api, "harbor-api", "Go, HTTP", "Console API, agent API, sign-in, restores")
    Container(sched, "harbor-scheduler", "Go, long-lived", "Turns schedules into jobs, retries, retention sweeps")
    Container(web, "Console", "TypeScript, static", "Sources, schedules, snapshots, restores")
    ContainerDb(meta, "Metadata DB", "PostgreSQL 16", "Sources, snapshots, chunk index, jobs, audit log")
    ContainerQueue(queue, "Job queue", "PostgreSQL table, SKIP LOCKED", "Pending and running jobs")
  }
  Container(agent, "harbor-agent", "Go, per host", "Walks files, chunks, encrypts, uploads")
  System_Ext(store, "Object store")
  Lay_R(api, sched)

  Rel(admin, web, "uses", "HTTPS")
  Rel(web, api, "JSON over HTTPS")
  Rel(agent, api, "chunk lists, uploads", "HTTPS, mTLS")
  Rel(api, meta, "reads and writes", "SQL")
  Rel(sched, queue, "enqueues, claims", "SQL")
  Rel(api, store, "presigned URLs", "S3 API")
  Rel(agent, store, "puts chunks", "S3 API, presigned")
```

---

## 3. Components

### 3.1 harbor-api

The only process that accepts traffic from outside. It is stateless: every request reads and writes the metadata database, so any number of copies can run behind a load balancer.

Responsibilities:
- Console API: sources, schedules, retention policies, snapshots, restores, users.
- Agent API: registration, chunk-list negotiation, upload URLs, job status.
- Sign-in: OpenID Connect code flow; sessions are signed cookies with a 12-hour lifetime.
- Restores: builds a restore plan, hands out presigned download URLs, never streams chunk bytes itself.
- Audit: every change to a source, schedule, policy or user is appended to the audit log.

```ts
export interface Source {
  id: string;                 // ULID
  name: string;               // unique per team
  host: string;               // the agent's registered host name
  paths: string[];            // absolute paths to back up
  exclude: string[];          // glob patterns, matched against the path below each root
  schedule: string;           // cron expression in the team's time zone
  retention: RetentionPolicy;
  paused: boolean;
}

export interface RetentionPolicy {
  hourly: number;             // keep the last N hourly snapshots
  daily: number;
  weekly: number;
  monthly: number;
  minimumDays: number;        // never delete a snapshot younger than this
}
```

### 3.2 harbor-scheduler

One active scheduler per deployment, elected with a PostgreSQL advisory lock; a second copy waits on the lock and takes over within five seconds of the first one stopping.

Responsibilities:
- Turns each source's cron expression into a `backup` job at the right time, skipping a run when the previous one for that source is still going.
- Retries a failed job three times with exponential backoff (1, 4 and 16 minutes), then marks it failed and sends a notice.
- Runs the retention sweep nightly: marks snapshots outside the policy for deletion, then deletes chunks no snapshot references (section 6).
- Sends a weekly summary per team: snapshots taken, bytes added, failures, the oldest restorable point per source.

### 3.3 harbor-agent

A single static binary per host. It never holds the team's credentials for the object store: it asks the API for presigned URLs per chunk.

1. Walk the configured paths, skipping excluded patterns, and compare each file's size and modification time with the last snapshot's manifest.
2. Split changed files into content-defined chunks (FastCDC, 512 KB to 8 MB, average 2 MB).
3. Hash each chunk (BLAKE3) and send the list of hashes to the API, which answers with the hashes it does not have.
4. Encrypt only the missing chunks (XChaCha20-Poly1305, a per-team key) and upload them to the presigned URLs.
5. Send the snapshot manifest: every file, its metadata, and its ordered chunk hashes.

| Step | Network | Disk read | CPU |
|---|---|---|---|
| Walk | none | metadata only | low |
| Chunk and hash | none | changed files | high |
| Negotiate | one request per 10,000 chunks | none | low |
| Encrypt and upload | new chunks only | new chunks | medium |
| Manifest | one request | none | low |

### 3.4 Console

A static single-page application served by the API. It holds no secrets and talks only to the console API.

- Sources: list, create, pause, edit paths and exclusions.
- Snapshots: a calendar per source, a file browser per snapshot, a diff between two snapshots.
- Restores: pick files or folders, choose "download as archive" or "restore to host", follow progress.
- Settings: users and roles, notification addresses, retention defaults.

### 3.5 Metadata database

PostgreSQL 16. Every table carries `team_id`, and every query filters on it; row-level security enforces the same rule as a second line.

| Table | Rows (typical team) | Notes |
|---|---|---|
| `sources` | 10–50 | one per backed-up host and path set |
| `snapshots` | 10,000 | one per completed backup |
| `files` | 50 million | one row per file per snapshot, partitioned by month |
| `chunks` | 5 million | hash, size, reference count, stored-at |
| `jobs` | 100,000 | the queue and its history; finished jobs pruned after 90 days |
| `audit` | 20,000 | append-only |

### 3.6 Job queue

A table in the same database, claimed with `SELECT … FOR UPDATE SKIP LOCKED`, so no extra service is needed. A job has a kind (`backup`, `restore`, `sweep`, `verify`), a payload, and the state machine in section 5.

---

## 4. Contracts

### 4.1 Agent API

All agent calls use mutual TLS; the client certificate is issued at registration and names the host.

| Method | Path | Body | Answer |
|---|---|---|---|
| `POST` | `/agent/v1/register` | one-time token, host name | client certificate |
| `GET` | `/agent/v1/jobs` | none | the next job for this host, or 204 |
| `POST` | `/agent/v1/chunks/missing` | up to 10,000 hashes | the hashes not stored |
| `POST` | `/agent/v1/chunks/urls` | hashes | a presigned PUT URL per hash |
| `POST` | `/agent/v1/snapshots` | the manifest | snapshot id |
| `POST` | `/agent/v1/jobs/{id}/status` | progress or failure | 204 |

### 4.2 Manifest

```json
{
  "source": "01HZX3K8Q4M7V2N9P6R5T1W0YB",
  "startedAt": "2026-10-12T02:00:00Z",
  "finishedAt": "2026-10-12T02:07:41Z",
  "files": [
    {
      "path": "/srv/projects/notes/todo.md",
      "size": 2048,
      "mode": 420,
      "modified": "2026-10-11T18:22:05Z",
      "chunks": ["b3:7f4c…", "b3:09aa…"]
    }
  ]
}
```

### 4.3 Configuration

The API and scheduler read one file; every value can be overridden by an environment variable of the same name in upper case with `HARBOR_` in front.

```yaml
listen: ":8443"
database:
  url: "postgres://harbor@db.internal/harbor"
  max-connections: 20
store:
  endpoint: "https://s3.example.com"
  bucket: "harbor-chunks"
  region: "eu-west-1"
oidc:
  issuer: "https://login.example.com"
  client-id: "harbor-console"
notices:
  smtp: "smtp.example.com:587"
  from: "harbor@example.com"
limits:
  upload-mb-per-second: 50
  restore-parallel: 4
```

---

## 5. Job state machine

```mermaid
stateDiagram-v2
  [*] --> queued
  queued --> claimed: a worker takes it
  claimed --> running: agent reports start
  claimed --> queued: claim expires after 2 minutes
  running --> uploading: chunks negotiated
  uploading --> committing: every chunk stored
  uploading --> retrying: upload fails
  running --> retrying: agent reports an error
  retrying --> queued: backoff elapsed, attempts < 3
  retrying --> failed: attempts == 3
  committing --> done: manifest written
  committing --> failed: manifest rejected
  running --> cancelled: admin cancels
  uploading --> cancelled: admin cancels
  failed --> [*]
  cancelled --> [*]
  done --> [*]
```

Jobs for different sources run in parallel; two jobs for the same source never do. The cap is `limits.parallel` per team (default 3).

---

## 6. Retention and deletion

Deletion is two-phase so that a snapshot being written can never lose a chunk it just referenced.

1. **Mark.** The nightly sweep evaluates each source's policy and marks the snapshots it no longer keeps. Marked snapshots disappear from the console at once but stay restorable by an admin for seven days.
2. **Release.** After seven days the snapshot's rows are deleted and the reference count of each of its chunks is decremented in the same transaction.
3. **Collect.** Chunks with a zero reference count and a `stored_at` older than 24 hours are deleted from the object store, then from the `chunks` table. The 24-hour margin covers a backup that negotiated a chunk as present just before its count reached zero.

> A chunk is only ever deleted when no snapshot references it **and** no upload could have been told it exists. Both conditions are checked in the same transaction that deletes the row.

Policy evaluation keeps, for each bucket, the newest snapshot in it:

```bash
# Dry-run the sweep for one source and print what it would mark.
harbor-scheduler sweep --source 01HZX3K8Q4M7V2N9P6R5T1W0YB --dry-run \
  | jq -r '.marked[] | [.id, .takenAt, .reason] | @tsv' \
  | column -t
```

---

## 7. Security

- **Encryption.** Chunks are encrypted on the host before upload with a per-team key. The key is wrapped by a key derived from the team's recovery passphrase and stored wrapped; the service cannot read chunk contents.
- **Credentials.** Agents never see object-store credentials; presigned URLs expire after 15 minutes and are scoped to one object.
- **Isolation.** Every row carries `team_id`; row-level security policies reject a query without the session's team set.
- **Sign-in.** OIDC only; no local passwords. Sessions are bound to the user agent and expire after 12 hours.
- **Audit.** Changes to sources, schedules, policies, users and keys are appended to `audit`, which the application role can insert into but not update or delete.

Threats considered, and the answer to each:

| Threat | Answer |
|---|---|
| A stolen agent certificate | Revocable per host; it can only upload chunks and manifests for its own sources |
| A compromised object store | Chunks are encrypted; names are hashes of ciphertext, not plaintext |
| A malicious team member | Roles: members restore their own files only; admins are audited |
| A replayed upload URL | Single object, 15-minute expiry, content hash checked on commit |
| Lost recovery passphrase | Unrecoverable by design; the console says so at setup and asks for a second confirmation |

---

## 8. Performance budgets

| Measure | Budget | Measured (v0.3) |
|---|---|---|
| Incremental backup, 200,000 files, 1% changed | < 2 min | 48 s |
| Chunk negotiation, 10,000 hashes | < 300 ms | 120 ms |
| Restore plan, 50,000 files | < 2 s | 0.9 s |
| Console snapshot list, 10,000 snapshots | < 200 ms | 85 ms |
| Retention sweep, 50 sources | < 5 min | 1 min 40 s |

Budgets are checked by `make bench` against a fixture team of 50 sources; a regression of more than 20% fails CI.

---

## 9. Operations

Deploying is a container image per binary and one database migration step:

```bash
set -euo pipefail
image="registry.example.com/harbor"
version="$(git describe --tags)"
docker build -t "$image-api:$version" -f deploy/api.Dockerfile .
docker build -t "$image-scheduler:$version" -f deploy/scheduler.Dockerfile .
harbor-api migrate --database "$HARBOR_DATABASE_URL"
kubectl set image deploy/harbor-api api="$image-api:$version"
kubectl set image deploy/harbor-scheduler scheduler="$image-scheduler:$version"
```

Health checks:
- `GET /healthz` answers 200 when the process is up.
- `GET /readyz` answers 200 when the database is reachable and migrations are current.
- The scheduler reports `harbor_scheduler_leader 1` on its metrics endpoint while it holds the lock.

Alerts page the on-call admin when a source has had no successful backup for twice its schedule interval, when the queue holds a job older than an hour, or when the object store answers errors for more than five minutes.

---

## 10. Decisions (ADR log)

Format: short ADRs. Status is one of proposed, accepted, superseded.

### ADR-0001: One database for metadata and the queue
Status: accepted.
A separate queue service would be one more thing to run for teams of a few people. `SKIP LOCKED` handles the load we expect (thousands of jobs a day) with room to spare.

### ADR-0002: Content-defined chunking
Status: accepted.
Fixed-size chunks re-upload everything after an insertion near the start of a file. FastCDC keeps chunk boundaries stable across edits.

### ADR-0003: Encrypt on the host
Status: accepted.
The service should not be able to read backups. The cost is that a lost passphrase loses the data; the console makes that explicit.

### ADR-0004: Presigned URLs instead of proxying uploads
Status: accepted.
Proxying every byte through the API would make it the bottleneck and the most expensive part to run. Presigned URLs keep the API small.

### ADR-0005: BLAKE3 for chunk hashes
Status: accepted.
Fast on every platform the agent runs on, with no known weaknesses; SHA-256 was measured three times slower on the reference laptop.

### ADR-0006: Advisory lock for scheduler leadership
Status: accepted.
No extra coordination service; failover within five seconds is enough for schedules measured in hours.

### ADR-0007: Two-phase deletion
Status: accepted.
Deleting chunks in the same pass that marks snapshots raced with uploads that had just been told a chunk exists (section 6).

### ADR-0008: Partition `files` by month
Status: accepted.
The table grows by tens of millions of rows a year per team. Monthly partitions make retention a partition drop instead of a long delete.

### ADR-0009: Static console
Status: accepted.
Server-side rendering would add a runtime for a handful of pages. The console is built once and served by the API.

### ADR-0010: OIDC only
Status: accepted.
Local passwords mean password resets, lockouts and breach checks. Every team we target already has an identity provider.

### ADR-0011: Mutual TLS for agents
Status: accepted.
Bearer tokens on hosts end up in shell history and support tickets. A certificate per host is revocable and never typed.

### ADR-0012: Retry three times, then notify
Status: accepted. Supersedes the unlimited retries of v0.1.
Unlimited retries hid broken hosts for weeks. Three attempts cover transient network failures; anything longer needs a person.

### ADR-0013: Weekly summary instead of per-job mail
Status: accepted.
Per-job mail was filtered away within a week by every pilot team. Failures still mail at once; successes are summarised.

### ADR-0014: Restore plans before bytes
Status: proposed.
Computing the full plan (files, chunks, sizes) before the first download lets the console show an accurate size and time, and lets a restore resume after an interruption.
