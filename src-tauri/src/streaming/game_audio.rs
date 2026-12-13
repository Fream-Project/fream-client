//! Remote Play host: the game's own virtual audio output
//!
//! The game is launched with `PULSE_SINK` / `PIPEWIRE_NODE` pointing at a null sink created for it, so it
//! plays ONLY there: the host's speakers stay silent, and the stream records exactly the game's sound from
//! the sink's monitor, `pacat --record --device=<sink>.monitor`, nothing else that plays on the host
//! Works with PipeWire, pipewire-pulse and PulseAudio alike

use std::process::Stdio;

const SINK_PREFIX: &str = "fream_rp_";

/// A null sink that lives as long as this value, unloaded on drop
#[derive(Debug)]
pub struct VirtualAudioSink {
    pub name: String,
    module_id: u32,
}

impl VirtualAudioSink {
    /// Creates the sink `fream_rp_<tag>`, a leftover sink of the same name from a crashed run is removed first
    ///
    /// # Arguments
    /// * `tag` - &str
    ///
    /// # Returns
    /// Result<Self, String>
    ///
    /// # Errors
    /// Err with the reason when it fails
    pub fn create(tag: &str) -> Result<Self, String> {
        let clean: String = tag.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect();
        let name = format!("{}{}", SINK_PREFIX, clean);
        unload_sinks(|args| sink_name_of(args) == Some(name.as_str()));
        let out = crate::system::host_env::command("pactl")
            .args([
                "load-module",
                "module-null-sink",
                &format!("sink_name={}", name),
                // Low priority: the virtual sink must never become the host's default output
                "sink_properties=device.description=Fream-Remote-Play priority.session=0 priority.driver=0",
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("pactl: {}", e))?;
        if !out.status.success() {
            return Err(format!("pactl load-module failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let module_id = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .map_err(|_| "pactl returned no module id".to_string())?;
        rp_log!("[RP-AUDIO] virtual audio output '{}' created (module {})", name, module_id);
        Ok(Self { name, module_id })
    }

    /// Source that carries everything played into the sink
    ///
    /// # Returns
    /// String
    pub fn monitor(&self) -> String {
        format!("{}.monitor", self.name)
    }

    /// Environment that makes a launched program play into this sink, PulseAudio clients incl, wine/Proton, native
    /// PipeWire clients
    ///
    /// # Returns
    /// [(&str, String), 2]
    pub fn env(&self) -> [(&'static str, String); 2] {
        [("PULSE_SINK", self.name.clone()), ("PIPEWIRE_NODE", self.name.clone())]
    }
}

impl Drop for VirtualAudioSink {
    /// Unloads the audio module
    fn drop(&mut self) {
        let _ = crate::system::host_env::command("pactl")
            .args(["unload-module", &self.module_id.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        rp_log!("[RP-AUDIO] virtual audio output '{}' removed", self.name);
    }
}

/// Helper Method: `sink_name=` value of a module's argument string
///
/// # Arguments
/// * `args` - &str
///
/// # Returns
/// Option<&str>
fn sink_name_of(args: &str) -> Option<&str> {
    args.split_whitespace().find_map(|a| a.strip_prefix("sink_name="))
}

/// Helper Method: Unloads every null sink module whose argument string matches `pred`.
///
/// # Arguments
/// * `pred` - impl Fn(&str) -> bool
fn unload_sinks(pred: impl Fn(&str) -> bool) {
    let Ok(out) = crate::system::host_env::command("pactl")
        .args(["list", "short", "modules"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return;
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut cols = line.split('\t');
        let (Some(id), Some(module), args) = (cols.next(), cols.next(), cols.next().unwrap_or("")) else { continue };
        if module == "module-null-sink" && pred(args) {
            let _ = crate::system::host_env::command("pactl")
                .args(["unload-module", id])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// Removes virtual sinks a crashed Fream left behind, called once at startup
pub fn remove_leftover_sinks() {
    unload_sinks(|args| sink_name_of(args).is_some_and(|n| n.starts_with(SINK_PREFIX)));
}

#[cfg(test)]
#[path = "../../tests/streaming/game_audio_test.rs"]
mod tests;
