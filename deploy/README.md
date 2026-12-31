# Running our server

> **Not run yet.** These files were written on a computer without Docker. The server itself is tested against PostgreSQL and a local directory, but not against a real S3 store. Try everything with invented data first. This is for our own service; running your own server is not supported.

The server stores encrypted records and has no key to read them. It does see account IDs, sizes and times.

```sh
cd deploy
cp .env.example .env && chmod 600 .env      # then fill it in
docker compose up -d --build
curl -i https://health.example.com/v1/vaults   # 401: it runs, and wants a signature
```

- Each release has an image, `ghcr.io/iamwehi/anamnesis-server`, for amd64 and arm64. `docker compose up -d --build` builds from the code instead.
- **Choose the domain with care.** Passkeys are tied to `HL_RP_ID` for ever.
- **One server process.** Nonces, rate limits and hints live in its memory, so do not start a second one.
- With another proxy than Caddy: keep port 8080 closed to the outside, set `HL_PROXIES` to the number of proxies, let each add to `X-Forwarded-For`, pass on WebSockets, allow bodies of 40 MB, do not buffer answers under `/v1/ai/`, and write no access log.
- **Pushes are not connected.** Until there are keys from Apple and Google, the server only notes them in memory (see `HUMAN.md`).
- Logs hold no bodies, addresses or full IDs. Delete them after 14 days.

## Backups

If the database is lost, so is everything that people have only there. Copy both stores, **the database first**, so that every file it names is in the later copy:

```sh
docker compose exec -T postgres pg_dump -U hl -Fc hl > hl-$(date +%F).dump
```

- Delete copies after 30 days: what people delete has to be gone from them by then.
- After a restore, deletions made since the copy have to be repeated.
- After a restore, clients report that the server holds back data. That is intended: they cannot tell a restore from an attack. Their devices still have everything, and send again what the server lacks only if it is their own.
- Try a restore before you need one.
