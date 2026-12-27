# Teleshelf

Encrypted cloud storage in your own private Telegram channel, as an app for Linux and Windows and as a normal folder. Written in Rust.

![All files, with folders and what was added lately](docs/img/shelf.png)

- **Encrypted before it leaves your computer.** Telegram only sees scrambled files with meaningless names.
- **Your Telegram account stays out of it.** A bot of your own moves the files.
- **Files of any size.** Large ones are split, and put together again by themselves.

> [!WARNING]
> Teleshelf isn't made or approved by Telegram, and **Telegram's rules for bots don't allow using them as cloud storage**. Your bot, channel or account could be limited or closed without warning. Always keep another copy of what you can't lose.

## Features

| | |
|---|---|
| ![Photos by month](docs/img/photos.png) | ![A synced folder as a list, with a recording playing](docs/img/list.png) |
| Photos and videos by month, with albums and favourites | See what's on this PC and what's only in the cloud |

**Files**
- Drag and drop, search, sorting, trash, duplicates, first pages of PDFs
- Copy pictures and files to other programs, and paste files or screenshots with Ctrl+V
- Bring in files that are already in Telegram: forward them to the channel and pick a folder, nothing is uploaded again
- Copy a folder once, or keep it synced: new and changed files go up by themselves
- The shelf as a folder, `Teleshelf` in your home folder, and entries in the right-click menu of Dolphin or Explorer (both optional)
- Files that are still on your PC open from there, without a download
- Uploads go on where they were after a lost connection or a restart

**Playing**
- Videos play in the window, with a smaller 720p version for slow connections
- Music and recordings with a playlist and speed from 0.5× to 2×
- Long ones go on where you stopped

**Safety**
- A recovery key opens the shelf on any computer, also with a new bot
- A spare channel with a copy of everything
- A passcode that locks the app
- An optional account (username and password, no email) that saves your codes, locked with your password

**Looks**
- Two layouts, *Cloud* (above) and *Chat* (below), six themes, accent colours, your own background

![The chat layout in light colours](docs/img/chat.png)

## Install

### Windows

For Windows 10 and 11, 64-bit. Download the `setup` file from [Releases](https://github.com/nagasab221/Teleshelf/releases/latest) and open it. It installs for your user only, without an administrator, and offers new versions by itself. Take it off again under *Settings → Apps*.

The program isn't signed with a paid certificate, so Windows may warn about it: *More info → Run anyway*.

Everything else is optional:

| What | For |
|---|---|
| [WinFsp](https://winfsp.dev/rel/) | The folder. Without it, other programs get a copy to look at |
| `winget install Gyan.FFmpeg` | Previews and small versions of videos |
| `libmpv-2.dll` ([mpv-dev-x86_64](https://github.com/shinchiro/mpv-winbuild-cmake/releases/latest)) in `%LOCALAPPDATA%\Programs\Teleshelf` | Playing inside Teleshelf |
| `winget install oschwartz10612.Poppler` | First pages of PDFs |

### Linux

Paste this into a terminal (64-bit Linux):

```sh
curl -fsSL https://raw.githubusercontent.com/nagasab221/Teleshelf/main/get.sh | sh
```

It downloads the finished program and installs it for your user only, without root. Teleshelf offers new versions by itself. To take it off again, put `-s -- --remove` after `sh`.

You can also download it from [Releases](https://github.com/nagasab221/Teleshelf/releases/latest), unpack it and run `./install.sh`.

<details>
<summary>Build it yourself</summary>

You need [Rust](https://rustup.rs) and a C compiler. For Windows, see [packaging/windows.ps1](packaging/windows.ps1), or [packaging/windows.sh](packaging/windows.sh) to make it on Linux.

```sh
git clone https://github.com/nagasab221/Teleshelf
cd Teleshelf
./install.sh
```

</details>

Optional packages:

| Package | For |
|---|---|
| `fuse3` | The folder |
| `ffmpeg` | Previews and small versions of videos |
| `mpv` (libmpv) | Playing inside Teleshelf |
| `poppler` (`pdftoppm`) | First pages of PDFs |

## Set up

Press *Get started*; the app shows every step. It takes about ten minutes, and you need:

1. An **API ID and hash** from [my.telegram.org](https://my.telegram.org/apps)
2. A **bot token** from [@BotFather](https://t.me/BotFather)
3. A **private channel** with the bot as an admin

At the end you get a **recovery key**. Keep it somewhere other than this computer: without it nobody can open your files.

**On another computer:** press *Log in* and use your account, or the recovery key.

## Good to know

- **One tick:** only on this computer so far. **Two ticks:** in the channel.
- Syncing goes one way, from the PC to the shelf. Deleting on one side doesn't delete on the other.
- Files you forward from other chats stay as they were sent, with an open lock beside them. *Encrypt* in their menu sends them again, encrypted.
- On Windows, two names that differ only in case are one, and some characters aren't allowed. Such files show up in the folder under a similar name; on the shelf they keep their own.
- Copies and previews on your computer aren't encrypted. Use an encrypted disk if that matters to you.
- A click opens. To choose files, point at one and click its small box. **Ctrl+L** locks, **Ctrl+Q** quits.

## How it works

Every file has its own key and is sealed in 512 KB blocks with XChaCha20-Poly1305, in parts of up to 1.9 GB. The list of files is a local database with an encrypted copy pinned in the channel. If that's lost too, it can be rebuilt from the labels on the files.

| Path | |
|---|---|
| `src/engine` | Uploads, downloads, syncing, spare channel |
| `src/tg.rs` | Telegram, through [grammers](https://codeberg.org/Lonami/grammers) |
| `src/mount` | The folder (FUSE on Linux, WinFsp on Windows) |
| `src/os` | What each system does its own way |
| `src/app` | The window ([egui](https://github.com/emilk/egui)) |
| `server` | The account server, a Cloudflare Worker ([details](server/README.md)) |

Run the tests with `cargo test --lib`. To use servers of your own, change the addresses in `src/account.rs` and `src/update.rs`.

## License

[MIT](LICENSE). The font, Open Sans, has [its own](assets/OpenSans-OFL.txt).

The folder on Windows is made possible by [WinFsp - Windows File System Proxy](https://github.com/winfsp/winfsp), Copyright (C) Bill Zissimopoulos.
