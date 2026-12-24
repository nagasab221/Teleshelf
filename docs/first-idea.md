# Teleshelf: start here

For a new Claude Code session: read this whole file, get the answers under "Please decide", then start at step 1. **No code has been written yet.** "Teleshelf" is only a working name.

## What I asked for
- My own Rust app that uses Telegram as cloud storage.
- Files over 2 GB are split on upload and merged again on download.
- I don't want to trust anything with my Telegram account.
- It mounts as a folder **and** is an app: the same files show in both.

**Goal:** one app that keeps files in a private Telegram channel, shown both in its own window and as a normal folder.

## Your Telegram account stays out of it
- The app logs in as a **bot you create**, never as you. The bot only sees the one private channel you add it to.
- Bots can upload, download, pin and delete through Telegram's direct protocol, in parts of up to about 2 GB.
- If Telegram bans the bot, you add a new one to the same channel and the files should still be there.
- You make a free API ID once on Telegram's site. It identifies the app and gives no access to your account.

## How it works
- **Encryption:** always on. Contents and names are locked on your PC first; Telegram sees only random names and sizes.
- **Splitting:** 1.9 GB parts read straight from the original file, and written straight into place on download.
- **File list:** a small database on your PC, plus an encrypted copy pinned in the channel. Each part also carries its own label, so the list can be rebuilt.
- **Folder:** appears at `~/Telegram Drive` in Dolphin and every other app. Opening a file fetches only the pieces needed.
- **Copying in:** files wait in a local cache and upload in the background, with progress in the app.
- **Window:** same look as Demuse and compact: folders, search, drag and drop, transfers, tray icon. Closing it keeps the folder working.

## Steps, each one usable and tested before the next
1. Core and commands: bot login, encryption, split, upload, download, merge, resume, checksums.
2. File list, its copy in the channel, and a full restore test starting from an empty PC.
3. The app window.
4. The folder, read-only first (including playing video from it), then copying in, renaming and deleting.
5. Tray, start at login, cache size limit, trash with undo.

## Suggestions
- Make it a separate app, reusing Demuse's look and parts of its code. A bug in one can't break the other.
- Upload one or two files at a time and obey Telegram's wait times, to keep the ban risk low.
- Save the recovery key outside this PC. **Without it, nobody can open the files, including you.**
- Don't run programs or edit big projects inside the folder; it suits storing and watching.
- Keep a second copy of anything important. Telegram promises nothing.

## Please decide
- Bot login as above (my pick), or your own account?
- Roughly how much will you store, and how big may the local cache get? I'd start at 20 GB.
- Linux only for now (my pick), or Windows too? The folder part needs separate work there.
- A name? I'll use "Teleshelf" until you choose.

## Already checked (24 Dec 2026)
- **Bots, from Telegram's method docs:** they can log in, upload parts, download, send files, pin, delete, read channel details and fetch messages by ID.
- **Bots can't read channel history** (`messages.getHistory` is for users only). So find the pinned file list through `channels.getFullChannel`, and rebuild by fetching message IDs in order with `channels.getMessages`.
- **Don't use the normal Bot API:** it stops at 50 MB up and 20 MB down. Use the direct protocol (MTProto).
- **Upload pieces are 512 KB**, and the size limit depends on the number of pieces, so stay under 2000 MiB per part.
- **Libraries:** `grammers-client` 0.12.0 (Telegram, on Codeberg), `fuser` 0.23.0 (folder), `rusqlite` 0.44.0 (file list), `chacha20poly1305` 0.11.0 (encryption).
- **This PC:** `/dev/fuse` and `fusermount3` are there, cargo is 1.100.0, and `/home` has 634 GB free.
- **Demuse** is at `~/Projects/Demuse` (Rust, egui/eframe 0.35). Its look, tray and window code are in `src/app`.

## Not checked yet
- That grammers handles bot login, big uploads and downloads from any position. Test this first.
- That a replacement bot can open files the old bot uploaded. Test it with two bots.
- Real speeds and wait times for a bot.

## Why not Teldrive
It splits, merges, resumes and mounts, but it needs a PostgreSQL server and a login to my own account, encryption is optional, and losing its database loses track of every file.

## Rules on Telegram
- The terms advertise unlimited cloud storage, and I found no rule against personal storage.
- Unofficial apps are watched for abuse. Some people report bots banned after very heavy daily uploads.
- So: one or two uploads at a time, wait the full time on `FLOOD_WAIT`, and never use extra bots to get around limits.

## Needed from me
1. An API ID and hash from https://my.telegram.org
2. A bot token from @BotFather
3. A private channel with the bot added as admin (post, edit and delete messages)

Keep the token, hash and recovery key out of this file, out of git and out of chat. The app should ask for them itself.
