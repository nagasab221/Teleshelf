# Teleshelf

Your files, encrypted, in a private Telegram channel of your own. You see them in Teleshelf's window and as a normal folder on your computer.

- Files are locked on your computer before they leave. Telegram only sees scrambled files with meaningless names.
- A bot that belongs to you moves the files. Teleshelf never signs in to your Telegram account.
- Your files go to your channel and nowhere else. An account is optional and only saves your codes, locked with your password, so that another device can open the shelf with a username and a password.
- Files of any size: large ones are split and put together again by themselves.

## Please know this first

Teleshelf isn't made or approved by Telegram, and **Telegram's rules for bots don't allow using them as cloud storage**. It could remove your bot or channel, or limit your account, without a warning. If the bot goes, you make a new one and carry on. If the channel goes, its files are gone. A spare channel (below) helps against that, but not if Telegram closes your account. **Always keep another copy of what you can't lose.**

The **recovery key** you get during setup is the only way to open your files on another computer. Nobody can replace it.

## Install (Linux)

1. Unpack the archive and run `./install.sh` in it. It installs for your user only and needs no root.
2. For the folder you need the package `fuse3`, for previews and small versions of videos `ffmpeg`, and to play videos inside Teleshelf `mpv` (its library, libmpv). Without mpv, videos open in another program.
3. Start **Teleshelf** from the menu.

`./install.sh --remove` takes it off again. Without a finished program in the folder, the script builds one, which needs Rust.

## Set up

Press *Get started* and Teleshelf shows every step. In short, you need:

| What | Where |
|---|---|
| API ID and hash | [my.telegram.org](https://my.telegram.org/apps), under *API development tools* |
| A bot token | [@BotFather](https://t.me/BotFather), send `/newbot` |
| A private channel | In Telegram: *New Channel*, *Private Channel*. Teleshelf has a button that adds the bot. |

It takes about ten minutes. Each entry is checked at once.

## Every day

- **Add files:** drop them on the window, copy them into `~/Teleshelf`, or right-click in Dolphin and choose *Copy to Teleshelf once*.
- **A click opens.** To choose files instead, point at one and click the small box; then every click chooses, until you press Esc.
- **A small screen** beside a file: it's on this computer, as the original or a copy, and opens right away. **A cloud with an arrow:** it's only in the channel and is downloaded first.
- **One tick:** the file is only on this computer. **Two ticks:** it's in the channel.
- **Free up space here** removes the copy on this computer, **Keep on this PC** always keeps one.
- **Deleted files** wait in the trash for 30 days.
- **Copied once, or kept synced:** what you drop on the window, or send with *Copy to Teleshelf once* in Dolphin, goes up as it is at that moment. With *Keep synced with Teleshelf*, or *Sync from this PC* in a folder's menu, new and changed files in that folder go up by themselves while Teleshelf runs. Synced folders have a green sign, and are listed under *Synced folders* in the settings. It goes one way: deleting on one side doesn't delete on the other, and changes on the shelf don't come back. Links and unfinished downloads are left out.
- **Music and recordings** play in the window, one after the other, with a bar at the bottom: previous, next, speed, volume. Space pauses.
- **PDFs** show their first page (needs `pdftoppm`, from poppler).
- **Sorting:** the button at the top sorts by name, date or size, and each folder remembers it.
- The folder and the right-click menu can be switched off, in the setup and in the settings.
- **Looks:** under *Appearance* in the settings: two layouts, *Chat* (like Telegram) or *Cloud* (a column of folders, and files as cards), six themes, accent colours, and a background of your own.
- **Two bars** at the bottom left show the file that's moving and everything together, with the speed and the time left. You can quit at any time: an upload goes on where it was.
- **Files for other programs** are fetched whole first, with a progress bar, and then opened. Music and videos can start at once with *Play now*.
- **Originals:** a file that's still where you added it from opens from there, without a download.
- **Updates:** when a new version is out, a card on the left says so. *Update* fetches it and starts Teleshelf again; uploads go on where they were. The settings have a switch for it.
- **Your picture** at the top of the menu and the settings: click it to choose one. It's kept on the shelf, encrypted, so your other devices show it too. JPEG, PNG or WebP, up to 20 MB, at least 160 × 160 pixels.
- **Photos and videos** have favourites and albums, and the calendar at the top goes to a month. While choosing, the box beside a month takes all of it.
- **Videos play in the window.** For large ones a 720p version is made and kept next to the original, encrypted too. It plays first when the original isn't on this computer; *Original* switches over.
- **Make room on this computer:** *Storage*, *Free up space on this PC* compares a folder with the shelf byte for byte (by checksums, loading only about 20 MB) and lists what could be deleted here. It only moves files to the trash if you say so.
- **Duplicates:** *Storage*, *Find duplicates*.
- **Spare channel:** a second private channel to which Telegram copies everything. If the main one is lost, *Go on with the spare channel* makes it your shelf.
- With an account, how Teleshelf looks and works goes along to your other devices.
- **Passcode:** set one in the settings if others use this computer. It's asked for when Teleshelf starts and after a while without use; **Ctrl+L** locks at once. While locked, the folder is closed too. Forgotten? Log in to your account again or enter the recovery key, which takes it off.
- Closing the window leaves Teleshelf running in the panel. **Ctrl+Q** quits.

## On a new computer, or if the bot is banned

With an account: install Teleshelf, press *Log in*, and enter your username and password.

Without one: install Teleshelf, press *Log in*, then *Use the recovery key instead*, enter an API ID, hash and bot token (new ones are fine), make the bot an admin of the same channel, and enter your recovery key. Folders and names are back within minutes, and files are fetched when you open them.

If Teleshelf itself doesn't work any more but you can still open the channel: download the parts in Telegram and use *Unlock parts you downloaded yourself* in the settings. The recovery key is all it needs.

## Good to know

- A shelf can be open on two computers. Each sees the other's changes within a few minutes. If both change the same file at once, only the newer one is kept.
- Your codes and the recovery key are in the system's password store (KWallet, GNOME Keyring). With a passcode they're locked with it there.
- What's kept on this computer for speed (copies of files, previews, the list of files) isn't encrypted, with or without a passcode. Use an encrypted disk if that matters to you.
- With the folder switched off, files that you open with other programs come from a hidden folder that's there only while Teleshelf runs.
- `TELESHELF_HOME=/some/folder teleshelf` opens a second shelf, kept apart from the first.
