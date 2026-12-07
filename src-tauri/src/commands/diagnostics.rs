use serde::Serialize;

use crate::error::{HushError, Result};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecAvailability {
    pub format: String,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackDiagnostics {
    pub gstreamer_initialized: bool,
    pub playback_pipeline_available: bool,
    pub audio_sink_available: bool,
    pub codecs: Vec<CodecAvailability>,
}

fn any_factory(names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| gstreamer::ElementFactory::find(name).is_some())
}

fn collect_playback_diagnostics() -> PlaybackDiagnostics {
    let initialized = gstreamer::init().is_ok();
    let available = |names: &[&str]| initialized && any_factory(names);

    PlaybackDiagnostics {
        gstreamer_initialized: initialized,
        playback_pipeline_available: available(&["playbin"]) && available(&["decodebin"]),
        audio_sink_available: available(&[
            "autoaudiosink",
            "pulsesink",
            "pipewiresink",
            "alsasink",
            "wasapisink",
            "osxaudiosink",
        ]),
        codecs: [
            ("FLAC", &["flacdec", "avdec_flac"][..]),
            ("MP3", &["mpg123audiodec", "avdec_mp3", "mad"][..]),
            ("AAC", &["avdec_aac", "faad"][..]),
            ("Opus", &["opusdec", "avdec_opus"][..]),
            ("Vorbis", &["vorbisdec", "avdec_vorbis"][..]),
        ]
        .into_iter()
        .map(|(format, factories)| CodecAvailability {
            format: format.to_string(),
            available: available(factories),
        })
        .collect(),
    }
}

#[tauri::command]
pub async fn get_playback_diagnostics() -> Result<PlaybackDiagnostics> {
    tauri::async_runtime::spawn_blocking(collect_playback_diagnostics)
        .await
        .map_err(|err| HushError::Other(err.to_string()))
}
