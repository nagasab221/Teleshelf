# Teleshelf accounts

A small Cloudflare Worker with a D1 database. An account saves what's needed to open a shelf (API ID and hash, bot token, channel, recovery key), so that another device only asks for a username and a password. It holds no files.

## What the server knows
The username, two hashes, two locked boxes, two dates. It can't open the boxes. All of this happens on the device:

    master    = Argon2id(password, salt = BLAKE3-derive("teleshelf v1 account salt", username)[..16], 64 MiB, 3 rounds, 1 lane, 32 bytes)
    auth      = BLAKE3-derive("teleshelf v1 account login", master)       sent, as hex
    lock      = BLAKE3-derive("teleshelf v1 account box", master)         never leaves the device
    recovery  = BLAKE3-derive("teleshelf v1 account recovery", recovery key)       sent, as hex
    rlock     = BLAKE3-derive("teleshelf v1 account recovery box", recovery key)   never leaves the device
    box       = base64(nonce(24) + XChaCha20-Poly1305(lock, JSON, associated data = username))
    rbox      = the same with rlock

Usernames are lowercase: 3 to 32 of `a-z 0-9 _ . -`. A leaked database allows guessing passwords, at the cost of Argon2 for each guess, so passwords have to be good.

## Calls
All are `POST` with JSON to `/v1/...`. Errors are `{"error": ...}`: `form`, `taken`, `wrong`, `wait` (with `seconds`), `server`.

- `signup` `{name, auth, recovery, box, rbox}`
- `login` `{name, auth}` gives `{box}`; `{name, recovery}` gives the box for the recovery key
- `save` `{name, auth or recovery, box, rbox, new_auth?}`
- `delete` `{name, auth}`

After 10 wrong tries for a name, a sender waits 15 minutes. A sender can make 5 accounts a day.

## Running it
    npm install
    npm test                     on this computer only
    npx wrangler login
    npx wrangler d1 create teleshelf-accounts      its id goes into wrangler.jsonc
    npx wrangler d1 migrations apply teleshelf-accounts --remote
    npx wrangler deploy
