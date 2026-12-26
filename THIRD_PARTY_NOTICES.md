# Third-party notices

The app downloads these programs from their publishers during setup and runs them separately. It doesn't include or change them.

- [yt-dlp](https://github.com/yt-dlp/yt-dlp): Unlicense, with bundled components under their own licenses.
- [FFmpeg](https://ffmpeg.org/legal.html), built by [ffmpeg-static](https://github.com/eugeneware/ffmpeg-static): GPL-3.0-or-later.
- [Node.js](https://github.com/nodejs/node/blob/main/LICENSE): MIT, with bundled components under their own licenses.

The app is built with Rust libraries listed in [`Cargo.toml`](Cargo.toml), chiefly [egui](https://github.com/emilk/egui) and [rodio](https://github.com/RustAudio/rodio) (MIT or Apache-2.0). `cargo tree --format "{p} {l}"` lists every one with its license.

It reads public listings from the [Internet Archive](https://archive.org/developers/), [Openverse](https://api.openverse.org/) (for Jamendo), Apple's [charts](https://rss.marketingtools.apple.com/) and [iTunes Search API](https://performance-partners.apple.com/search-api), and, for Amazon Music links, [MusicBrainz](https://musicbrainz.org/doc/About/Data_License). Lyrics, when turned on, come from [LRCLIB](https://lrclib.net).

MusicDownloader isn't affiliated with any of the services it opens links from.
