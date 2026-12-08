use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::io::Cursor;

const HUB_MUSIC_BYTES: &[u8] = include_bytes!(
    "../assets/Flower_In_A_Hurricane_feat_Tame_Impala_SZA_King_Gizzard_the_Lizard_Wizard_From.mp3"
);
pub const DEFAULT_VOLUME: f32 = 0.10;

pub struct MusicPlayer {
    _stream: OutputStream,
    _stream_handle: OutputStreamHandle,
    sink: Sink,
    volume: f32,
    muted: bool,
}

impl MusicPlayer {
    pub fn start_default() -> Result<Self, String> {
        let (stream, stream_handle) = OutputStream::try_default()
            .map_err(|e| format!("Dispositivo de áudio indisponível: {e}"))?;
        let sink = Sink::try_new(&stream_handle)
            .map_err(|e| format!("Falha ao iniciar reprodutor de áudio: {e}"))?;

        let cursor = Cursor::new(HUB_MUSIC_BYTES);
        let source = Decoder::new(cursor)
            .map_err(|e| format!("Falha ao decodificar música MP3: {e}"))?
            .repeat_infinite();

        sink.set_volume(DEFAULT_VOLUME);
        sink.append(source);
        sink.play();

        Ok(Self {
            _stream: stream,
            _stream_handle: stream_handle,
            sink,
            volume: DEFAULT_VOLUME,
            muted: false,
        })
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if self.volume > 0.0 && self.muted {
            self.muted = false;
        }
        self.apply_volume();
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if !self.muted && self.volume <= 0.0 {
            self.volume = DEFAULT_VOLUME;
        }
        self.apply_volume();
    }

    fn apply_volume(&self) {
        let effective = if self.muted { 0.0 } else { self.volume };
        self.sink.set_volume(effective);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_volume_is_ten_percent() {
        assert!((DEFAULT_VOLUME - 0.10).abs() < f32::EPSILON);
    }

    #[test]
    fn embedded_mp3_decodes_cleanly() {
        let decoder = Decoder::new(Cursor::new(HUB_MUSIC_BYTES));
        assert!(decoder.is_ok(), "embedded MP3 should decode without errors");
    }
}
