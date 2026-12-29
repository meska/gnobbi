//! The cpal device behind a name saved in «Audio», which comes from libwebrtc's list.
use cpal::traits::{DeviceTrait, HostTrait};

/// The system's own devices: what every sound uses when nothing was chosen.
fn host() -> cpal::Host {
    // With `pulseaudio` built in (`calls`) cpal would prefer it: the default stays on ALSA.
    #[cfg(target_os = "linux")]
    if let Ok(host) = cpal::host_from_id(cpal::HostId::Alsa) {
        return host;
    }
    cpal::default_host()
}

/// Where the chosen names are looked up. On Linux libwebrtc lists PulseAudio's descriptions, which
/// ALSA does not know; without `calls` nothing can be chosen.
fn named_host() -> Option<cpal::Host> {
    #[cfg(all(target_os = "linux", feature = "calls"))]
    return cpal::host_from_id(cpal::HostId::PulseAudio).ok();
    #[cfg(not(all(target_os = "linux", feature = "calls")))]
    Some(host())
}

/// The first of `devices` called `saved`; none when unset or unplugged.
fn pick<D>(devices: impl IntoIterator<Item = D>, name: impl Fn(&D) -> Option<String>, saved: Option<&str>) -> Option<D> {
    let saved = saved?;
    devices.into_iter().find(|d| name(d).as_deref() == Some(saved))
}

fn name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_owned())
}

/// The microphone called `saved`, else the default one.
pub(crate) fn input(saved: Option<&str>) -> Option<cpal::Device> {
    saved
        .and_then(|_| pick(named_host()?.input_devices().ok()?, name, saved))
        .or_else(|| host().default_input_device())
}

/// The output called `saved`, else the default one.
pub(crate) fn output(saved: Option<&str>) -> Option<cpal::Device> {
    saved
        .and_then(|_| pick(named_host()?.output_devices().ok()?, name, saved))
        .or_else(|| host().default_output_device())
}

/// cpal's PulseAudio host leaves the server's own buffer, seconds long: a playback then ends before
/// it is heard and a level meter lags.
pub(crate) fn short_buffer(device: &cpal::Device, config: &mut cpal::StreamConfig) {
    #[cfg(all(target_os = "linux", feature = "calls"))]
    if device.id().is_ok_and(|id| id.host() == cpal::HostId::PulseAudio) {
        config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate / 20);
    }
    #[cfg(not(all(target_os = "linux", feature = "calls")))]
    let _ = (device, config);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_chosen_device_is_found_by_name_and_left_to_the_default_otherwise() {
        let pick = |saved| super::pick(["Built-in", "Headset"], |d| Some((*d).to_owned()), saved);
        assert_eq!(pick(Some("Headset")), Some("Headset"));
        assert_eq!(pick(None), None);
        assert_eq!(pick(Some("Unplugged")), None);
    }
}
