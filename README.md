# MusicDownloader

**Save music from links, playlists, and searches on your own computer, in the best quality the source offers.**

[Download for Windows, Mac, or Linux](https://github.com/cristonj/MusicDownloader/releases/latest)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/app-dark.png">
  <img alt="The download list with an album from the Internet Archive, and one track's details beside it" src="docs/app-light.png">
</picture>

## Features

**Finding music**

- Paste a link to a song, album, or playlist, drop in a file, or search several services at once.
- Browse charts, and free music from the Internet Archive and Jamendo with each recording's license shown.
- Import Spotify, Apple Music, and Amazon Music links. The app finds each song elsewhere, says which upload it chose and why, and flags any match it isn't sure of.
- Check a playlist later and get only the songs added since.
- Turn on the log to watch each step as it happens.

**Sound**

- Always takes the best audio on offer, including lossless files where an artist gives them away.
- Compares other uploads of the same recording by measuring them, and can pick the best one for you.
- Measures loudness, peaks, and whether a "lossless" file was made from a lossy one.
- Prevents clipping, and adds a volume tag so players can even out loudness.
- Saves as FLAC, MP3, AAC, Opus, OGG, WAV, or AIFF, or keeps the original audio untouched.

**Files**

- Adds the title, artist, album, track number, and cover. Lyrics and playlist files are optional.
- Keeps everything you've saved under Recent, by day and playlist, and brings back unfinished downloads after a restart.

**The app**

- One small native program written in Rust. It sets up everything it needs, then keeps itself up to date.
- No account, ads, or tracking.
- Light and dark themes.

## Install

| | |
| --- | --- |
| Windows | [`MusicDownloader-Windows.exe`](https://github.com/cristonj/MusicDownloader/releases/latest/download/MusicDownloader-Windows.exe) |
| Mac (Intel and Apple silicon) | [`MusicDownloader-Mac.zip`](https://github.com/cristonj/MusicDownloader/releases/latest/download/MusicDownloader-Mac.zip) |
| Linux (x86-64) | [`MusicDownloader-Linux.tar.gz`](https://github.com/cristonj/MusicDownloader/releases/latest/download/MusicDownloader-Linux.tar.gz) |

Open it and follow the setup, which downloads about 95 MB of tools once.

The builds aren't signed, so your computer asks you to confirm the first time. On Windows, choose **More info**, then **Run anyway**. On a Mac, open **System Settings › Privacy & Security** and choose **Open Anyway**. To remove the app on Windows, use **Settings › Apps**.

## Supported sources

| Source | What it gives | Is saving allowed? |
| --- | --- | --- |
| Internet Archive, Jamendo | Audio, often lossless | Yes, within each recording's license |
| SoundCloud | Audio | When the uploader turned downloads on |
| Bandcamp | Audio | When the artist offers it, or with permission |
| YouTube, YouTube Music | Audio | Only with permission |
| Spotify, Apple Music, Amazon Music | Song names, matched to audio on YouTube or SoundCloud | Depends on where the audio comes from |
| Direct links and your own files | Audio | If you have the right to |

Spotify shows at most 100 songs of a playlist. Amazon Music works for songs and albums that MusicBrainz lists, but not playlists.

A lossy source stays lossy: saving it as FLAC keeps it from getting worse but can't bring back what's missing. For true lossless files of music you like, buying from the artist is often the best source. The app links to Bandcamp for that.

### Accounts

You don't need one. Signing in to SoundCloud gets the original files artists offer. YouTube Music Premium and SoundCloud Go+ have higher bitrates, but those plans don't include permission to save files, and the service may restrict your account.

## Terms and responsibility

You are responsible for what you download. Use the app only for music you own, music offered for download, or music you have permission to save. Copying without permission can be against the law as well as a service's terms. YouTube and SoundCloud limit downloading, and Spotify's terms forbid automated reading of its pages.

The app doesn't decrypt protected streams or answer checks meant for people. It comes with no warranty, and its authors accept no liability for how it is used. This isn't legal advice.

## Privacy

The app talks only to the services it opens or searches, to GitHub and Node.js for updates and tools, and to LRCLIB if you turn on lyrics. Your sign-ins, history, and settings stay on your computer.

## Development

You need [Rust](https://rustup.rs). Linux also needs `libasound2-dev`.

```sh
cargo run
cargo test
cargo test -- --ignored   # also uses the network, FFmpeg, and an installed browser
```

Set `MUSICDOWNLOADER_HOME` to keep a test copy's settings and tools apart from your own. Merging a new `version` in `Cargo.toml` to `main` publishes a release, which installed copies then update to.

Found a problem? [Open an issue](https://github.com/cristonj/MusicDownloader/issues).

## Credits

Built on [yt-dlp](https://github.com/yt-dlp/yt-dlp), [FFmpeg](https://ffmpeg.org), [Node.js](https://nodejs.org), and [egui](https://github.com/emilk/egui). See the [third-party notices](THIRD_PARTY_NOTICES.md).

[MIT license](LICENSE)
