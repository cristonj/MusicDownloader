//! Plays one decoded preview at a time.
use std::{fs::File, io::BufReader, path::Path, time::Duration};

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};

use crate::util::{Error, Result};

pub struct Playing {
    pub id: u64,
    pub length: Duration,
    player: Player,
    /// Sound stops when this closes, which also frees the audio device.
    _device: MixerDeviceSink,
    /// Holds the decoded file for as long as it plays.
    _folder: tempfile::TempDir,
}
impl Playing {
    pub fn start(id: u64, path: &Path, folder: tempfile::TempDir) -> Result<Self> {
        let mut device = DeviceSinkBuilder::open_default_sink()
            .map_err(|_| Error::other("No speakers or headphones were found."))?;
        device.log_on_drop(false);
        let source = Decoder::try_from(BufReader::new(File::open(path)?))
            .map_err(|_| Error::other("This audio can't be played."))?;
        let length = source.total_duration().unwrap_or_default();
        let player = Player::connect_new(device.mixer());
        player.append(source);
        Ok(Self { id, length, player, _device: device, _folder: folder })
    }
    pub fn finished(&self) -> bool {
        self.player.empty()
    }
    pub fn position(&self) -> Duration {
        self.player.get_pos().min(self.length)
    }
    pub fn seek(&self, to: Duration) {
        let _ = self.player.try_seek(to);
    }
}
