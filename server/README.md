# Lys server

Accounts, synchronization, tabs sent to another device and shared links. It stores encrypted data only: the keys stay in the browser, and passwords saved in Lys are never sent.

What the server can see: the account name, when a device was last used, and the number and size of the items.

## Install

You need a Linux server with Docker, and a domain that points to it.

```sh
cp .env.example .env   # then fill it in
docker compose up -d --build
curl https://your-domain/health
```

The tables are created at the first start, and updated at each new version.

## Panel

`/admin` shows how many computers and accounts there are: only totals, never a name. Lys opens it from the settings of an account that has the right, which is given by hand:

```sh
docker compose exec db psql -U lys -c "UPDATE accounts SET admin = true WHERE name = 'name'"
```

Computers are only counted when their user accepts. Each one says at most once a day that it is there, without any identifier, and the server keeps totals by day.

## Back up

```sh
docker compose exec -T db pg_dump -U lys -Fc lys > lys.dump
docker compose exec -T db pg_restore -U lys -d lys --clean --if-exists < lys.dump
```

Keep the copies on another machine. After an old copy is restored, devices may have seen changes that the server no longer has, so ask people to sign out and in again.

## Develop

```sh
DATABASE_URL=postgres://lys:lys@localhost/lys cargo run
LYS_TEST_DATABASE=postgres://lys:lys@localhost/lys cargo test
```

Without `LYS_TEST_DATABASE`, the tests that need a database do nothing.

| Variable | Use |
| --- | --- |
| `DATABASE_URL` | PostgreSQL database |
| `LYS_LISTEN` | Address and port, `127.0.0.1:8787` by default |
| `LYS_BEHIND_PROXY` | `1` when a proxy gives the address of visitors in `X-Forwarded-For` |
