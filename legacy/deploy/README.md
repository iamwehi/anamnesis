# Self-hosting the Anamnesis server

> **Not run yet.** The Dockerfile, `compose.yaml` and `Caddyfile` were written on a computer without Docker. The server itself is tested against PostgreSQL and a local blob directory, but not against an S3 store. Try everything with test data first.

The server stores encrypted records. It has no key to read them, and neither do you. It does see accounts, IDs, sizes and times.

## Start

You need Docker with Compose, a domain that points to the machine, and open ports 80 and 443.

```sh
cd deploy
cp .env.example .env && chmod 600 .env   # then fill it in
docker compose up -d --build
curl https://health.example.com/healthz  # ok
```

Choose the domain with care: **passkeys are tied to it for ever.**

The apps must be built for your server too. Set the Android and Apple values in `.env`, or passkeys will not work in them.

## TLS

The apps need HTTPS. The compose file uses Caddy, which gets a certificate by itself. With another proxy:

- Forward to port 8080 and keep that port closed to the outside.
- Make it replace or append to `X-Forwarded-For`, and set `ANAMNESIS_TRUSTED_PROXIES` to the number of proxies.
- Pass on `Content-Length`: file uploads need it. Allow bodies of 80 MB, and turn off response buffering for `/v1/tinfoil/`.
- Turn off its access log, or leave out addresses, paths and queries.
- Set timeouts for slow clients. The server limits whole requests, not single header lines.

## Without Docker

```sh
cargo build --release -p anamnesis-server
```

Run `target/release/anamnesis-server` with the variables from `.env.example`. It needs PostgreSQL; the tests run on version 19. With `ANAMNESIS_BLOB_BACKEND=local` it needs no object store. Database migrations run at start.

## Backups

If you lose the database, everyone's records are gone. Back up both stores, **the database first**, so that every file it names is in the later copy:

```sh
docker compose exec -T postgres pg_dump -U anamnesis -Fc anamnesis > anamnesis-$(date +%F).dump
docker run --rm -v anamnesis_object-data:/data:ro -v "$PWD":/backup alpine tar czf /backup/objects-$(date +%F).tgz -C /data .
```

The second command copies a running store. Stop `objects` for a moment to be safe, or copy the bucket with an S3 tool.

- Restore the objects, then the database with `pg_restore --clean --if-exists`, and test this before you need it.
- **Deleted records live on in backups.** Decide how long you keep them, delete older ones, and tell your users the period. After a restore, deletions made since the backup have to be repeated.
- **A restore also undoes every "Sign out everywhere else"** made since the backup, so a stolen device gets in again. Tell your users to repeat it. In the same way, an agent whose access was ended after the backup can read the restored records again until the user next signs in. A deleted account is erased 7 days after its deletion, by the running server; one that was past its date in the backup is erased within a minute of the restore.
- After a restore, apps report that the log went back. That is intended: they cannot tell a restore from an attack.
- Keep `.env` in a safe place as well. It is not in these backups.

## Running it

- **Updates:** back up, `git pull`, `docker compose up -d --build`. Pin the image versions in `compose.yaml` first.
- **More instances:** several servers can share one database and one S3 bucket. Limits per address, and most limits on parallel requests, then count for each instance.
- **S3 buckets elsewhere:** keep the bucket private, leave versioning off, or deleted files stay, and add a rule that removes incomplete multipart uploads after a day.
- **AI:** put a Tinfoil API key in `TINFOIL_API_KEY`. You pay for your users' requests; set the daily limit to fit. An output limit below 32000 tokens makes long scans fail.
- **Logs** go to stderr as JSON: method, route pattern, status and duration, no addresses, tokens or IDs.
