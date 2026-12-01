use std::io::BufReader;
use std::path::PathBuf;
use std::sync::OnceLock;

use rodio::{Decoder, DeviceSinkBuilder, Player};

static SINK: OnceLock<Option<rodio::MixerDeviceSink>> = OnceLock::new();

pub fn play(path: Option<&str>, volume: f32, resource_dir: Option<&std::path::Path>) -> Result<(), String> {
    let sink = SINK.get_or_init(|| DeviceSinkBuilder::open_default_sink().ok());
    let Some(sink) = sink.as_ref() else {
        return Err("no audio output device".into());
    };
    let player = Player::connect_new(sink.mixer());

    let file_path: PathBuf = match path {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => {
            let dir = resource_dir.ok_or("no resource dir")?;
            dir.join("resources").join("chime.wav")
        }
    };
    let file = std::fs::File::open(&file_path)
        .map_err(|e| format!("sound file: {}", e))?;
    let source = Decoder::new(BufReader::new(file)).map_err(|e| format!("decode: {}", e))?;
    player.append(source);
    player.set_volume(volume.clamp(0.0, 1.0));
    player.detach();
    Ok(())
}
