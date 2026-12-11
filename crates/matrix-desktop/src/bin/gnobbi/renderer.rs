//! Which painter to try, in order. Linux: glow first (first frame ~40% sooner than wgpu), wgpu as fallback.
//! Every other platform: wgpu only (Metal, Vulkan, DX12; glow is not compiled in).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend { Glow, Wgpu }

/// `forced` is the value of `GNOBBI_RENDERER`; a forced backend has no fallback, an unknown value is ignored.
pub fn order(forced: Option<&str>, has_glow: bool) -> Vec<Backend> {
    match forced.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("wgpu") => return vec![Backend::Wgpu],
        Some(v) if v.eq_ignore_ascii_case("glow") && has_glow => return vec![Backend::Glow],
        Some("") | None => (),
        Some(v) => matrix_domain::qeprintln!("GNOBBI_RENDERER={v:?} ignored"),
    }
    if has_glow { vec![Backend::Glow, Backend::Wgpu] } else { vec![Backend::Wgpu] }
}

/// Runs `start` with each backend until one does not fail; returns the last error if all do.
pub fn first_ok<T, E>(order: &[Backend], mut start: impl FnMut(Backend) -> Result<T, E>) -> Result<T, E> {
    let mut last = None;
    for &b in order {
        match start(b) {
            Ok(v) => return Ok(v),
            Err(e) => { matrix_domain::qeprintln!("renderer {b:?} did not start, trying the next"); last = Some(e); }
        }
    }
    Err(last.expect("order is never empty"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_prefers_glow_then_wgpu() {
        assert_eq!(order(None, true), [Backend::Glow, Backend::Wgpu]);
        assert_eq!(order(Some(""), true), [Backend::Glow, Backend::Wgpu]);
    }

    #[test]
    fn other_platforms_are_wgpu_only() {
        assert_eq!(order(None, false), [Backend::Wgpu]);
        assert_eq!(order(Some("glow"), false), [Backend::Wgpu]);
    }

    #[test]
    fn env_forces_without_fallback_and_ignores_unknown() {
        assert_eq!(order(Some("wgpu"), true), [Backend::Wgpu]);
        assert_eq!(order(Some(" GLOW "), true), [Backend::Glow]);
        assert_eq!(order(Some("vulkan"), true), [Backend::Glow, Backend::Wgpu]);
    }

    #[test]
    fn failed_glow_falls_back_to_wgpu() {
        let mut tried = vec![];
        let r = first_ok(&order(None, true), |b| { tried.push(b); if b == Backend::Glow { Err("no gl") } else { Ok(b) } });
        assert_eq!(r, Ok(Backend::Wgpu));
        assert_eq!(tried, [Backend::Glow, Backend::Wgpu]);
    }

    #[test]
    fn forced_glow_failure_is_final_and_all_failing_returns_last_error() {
        assert_eq!(first_ok::<(), _>(&order(Some("glow"), true), |_| Err("no gl")), Err("no gl"));
        assert_eq!(first_ok::<(), _>(&order(None, true), |b| Err(format!("{b:?}"))), Err("Wgpu".to_string()));
    }
}
