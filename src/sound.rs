use std::io::Cursor;
use std::path::PathBuf;
use std::sync::OnceLock;

use rodio::{Decoder, DeviceSinkBuilder, Player};

static SINK: OnceLock<Option<rodio::MixerDeviceSink>> = OnceLock::new();
const CHIME: &[u8] = include_bytes!("../assets/chime.wav");

pub fn play(path: Option<&str>, volume: f32) -> Result<(), String> {
    let sink = SINK.get_or_init(|| DeviceSinkBuilder::open_default_sink().ok());
    let Some(sink) = sink.as_ref() else {
        return Err("no audio output device".into());
    };
    let player = Player::connect_new(sink.mixer());

    let source: Box<dyn rodio::Source<Item = f32> + Send> = match path {
        Some(p) if !p.is_empty() => {
            let file = std::fs::File::open(PathBuf::from(p))
                .map_err(|e| format!("sound file: {}", e))?;
            Box::new(
                Decoder::new(std::io::BufReader::new(file)).map_err(|e| format!("decode: {}", e))?,
            )
        }
        _ => Box::new(Decoder::new(Cursor::new(CHIME)).map_err(|e| format!("decode: {}", e))?),
    };
    player.append(source);
    player.set_volume(volume.clamp(0.0, 1.0));
    player.detach();
    Ok(())
}
