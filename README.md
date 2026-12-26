# MusicDownloader

A desktop app that downloads music. Paste a link to a song, album, or playlist, choose a file type, and it saves the files to your music folder.

## Install

Get the file for your computer from [the latest release](https://github.com/cristonj/MusicDownloader/releases/latest) and open it.

| | |
| --- | --- |
| Windows | `MusicDownloader-Windows.exe` |
| Mac | `MusicDownloader-Mac.zip` |
| Linux | `MusicDownloader-Linux.tar.gz` |

The first start sets everything up, including the programs it relies on (yt-dlp, FFmpeg, and Node.js, about 95 MB). After that the app and yt-dlp update themselves. You can turn that off in Settings.

The builds aren't signed, so Windows and macOS ask you to confirm the first time. On Windows, choose **More info**, then **Run anyway**. On a Mac, open **System Settings › Privacy & Security** and choose **Open Anyway**. To remove the app on Windows, use **Settings › Apps**.

## What it can open

- **Internet Archive and Jamendo:** live shows, netlabels, old records, and independent artists, offered for download and often lossless. The app shows each recording's license.
- **YouTube, SoundCloud, and Bandcamp:** songs, albums, playlists, and Bandcamp artist pages. Audio comes straight from the link.
- **Spotify, Apple Music, and Amazon Music:** these links only supply names. The app finds each recording on YouTube or SoundCloud, tells you which upload it chose and why, and flags any match it isn't sure of. Spotify shows at most 100 tracks of a playlist. Amazon Music works for songs and albums that MusicBrainz lists, but not playlists.
- **Direct audio links and files on your computer.**

**Browse** lists free music next to each service's chart, and searches them all at once. **Recent** keeps everything you've saved, by day and playlist. It can check a playlist for songs added since. Your list of unfinished downloads is also there when you reopen the app.

## Sound quality

It always takes the best audio the source offers. FLAC, the default, keeps that audio from getting worse but can't restore what a lossy source already dropped. **Original** saves the source untouched.

Click a track to see its details or measure its loudness, its peaks, and whether it lost its high end. **Compare** measures other uploads of the same recording and names the best. A setting can do that for every download.

Signing in under **Accounts** gets the original files that SoundCloud artists offer, and the higher bitrates of YouTube Music Premium and SoundCloud Go+. Your session stays on your computer.

Files get their title, artist, album, cover, and a volume tag that lets players even out loudness. Lyrics and playlist files are optional.

## Terms and responsibility

You are responsible for what you download. Download only music you own or have permission to download.

- **Allowed by the source:** the Internet Archive and Jamendo, within each recording's license, and SoundCloud tracks whose uploader turned downloads on.
- **Against the service's terms unless you have permission:** saving audio from YouTube, and from SoundCloud tracks without downloads turned on. This includes doing it while signed in to a paid plan, and the service may restrict your account.
- **Only names are read:** Spotify, Apple Music, and Amazon Music. Spotify's terms also forbid automated reading of its pages.

The app doesn't decrypt protected streams or answer checks meant for people. It comes with no warranty, and its authors accept no liability for how it is used. This isn't legal advice.

## Development

You need [Rust](https://rustup.rs). Linux also needs `libasound2-dev`.

```sh
cargo run
cargo test
cargo test -- --ignored   # also uses the network, FFmpeg, and an installed browser
```

Set `MUSICDOWNLOADER_HOME` to keep a test copy's settings and tools apart from your own. Merging a new `version` in `Cargo.toml` to `main` publishes a release, which installed copies then update to.

[MIT license](LICENSE). See also [third-party notices](THIRD_PARTY_NOTICES.md).
