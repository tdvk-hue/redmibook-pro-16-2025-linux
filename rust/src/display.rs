//! Built-in screen settings, shared by the CLI and the background service.
use crate::config::Config;
use crate::sys;

fn format_scale(s: f64) -> String {
    let clamped = if s.is_finite() { s.clamp(1.0, 3.0) } else { 2.0 };
    // Hyprland scales in steps of 1/120 but reports two decimals (1.67).
    let exact = (clamped * 120.0).round() / 120.0;
    format!("{exact:.6}").trim_end_matches('0').trim_end_matches('.').to_string()
}

/// "edid" in the settings means accurate colours. The panel is calibrated to
/// Display P3, so render to that. Hyprland's own "edid" preset would announce
/// BT.2020 on the wire while sending P3 values.
fn cm(cfg: &Config) -> &'static str {
    if cfg.display_color == "edid" { "dp3" } else { "srgb" }
}

fn write_hypr_display(monitor: &str, vrr: i64) {
    let lua = format!(
        "-- Managed by redmi-ctrl (REDMI Book Pro 16 2025 Tianma TL160MDMP03 10-bit 165Hz)\n\
         {monitor}\n\
         hl.config({{ misc = {{ vrr = {vrr} }}, render = {{ cm_auto_hdr = 0 }} }})\n"
    );
    let _ = sys::wr_atomic_str(sys::home_dir().join(".config/hypr/redmi-display.lua"), &lua);
}

/// Apply and save the screen settings. Scale, position and rotation belong to Omarchy's
/// monitor panel, so the ones in use are kept unless `what` is "scale".
/// Returns false, and saves nothing, when the built-in screen is off (lid
/// closed) or Hyprland refuses the change.
pub fn apply_display(cfg: &Config, what: &str) -> bool {
    let Some((now_scale, x, y, turn)) = sys::current_monitor_info(cfg.display_hz).place else {
        return false;
    };
    let hz = if cfg.display_hz == 120 { 120 } else { 165 };
    let scale = format_scale(if what == "scale" { cfg.display_scale } else { now_scale });
    let cm = cm(cfg);
    let vrr = cfg.display_vrr.clamp(0, 2);
    let monitor = format!(
        "hl.monitor({{ output = \"eDP-1\", mode = \"3072x1920@{hz}\", position = \"{x}x{y}\", scale = {scale}, transform = {turn}, bitdepth = 10, cm = \"{cm}\" }})"
    );
    let set_monitor = || {
        sys::hypr_apply(
            &monitor,
            "monitor",
            &format!("eDP-1,3072x1920@{hz},{x}x{y},{scale},transform,{turn},bitdepth,10,cm,{cm}"),
        )
    };
    let set_misc = || {
        sys::hypr_apply(
            &format!("hl.config({{ misc = {{ vrr = {vrr} }}, render = {{ cm_auto_hdr = 0 }} }})"),
            "misc:vrr",
            &vrr.to_string(),
        )
    };
    let ok = match what {
        "vrr" => set_misc(),
        "color" | "all" => set_misc() & set_monitor(),
        _ => set_monitor(),
    };
    if ok {
        write_hypr_display(&monitor, vrr);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_written_the_way_hyprland_reads_it() {
        assert_eq!(format_scale(2.0), "2");
        assert_eq!(format_scale(1.6), "1.6");
        assert_eq!(format_scale(1.67), "1.666667");
    }
}
