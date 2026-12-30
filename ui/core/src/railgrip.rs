//! The rule of the divider between the centre and the right rail: how far the rail may be
//! dragged and when a drag counts as a change worth saving. The window applies these while
//! the mouse moves; the file is written when the drag ends.

/// The rail's width when the person never moved the divider.
pub const DEFAULT_RAIL_WIDTH: f32 = 640.0;

/// The narrowest the rail can be: the task rows and the file tree still read.
pub const MIN_RAIL_WIDTH: f32 = 360.0;

/// The widest the rail can be: the centre keeps a usable minimum.
pub const MIN_CENTRE_WIDTH: f32 = 480.0;

/// The width a drag asks for, kept within the limits: never under the minimum, never so
/// wide that the centre is narrower than its minimum (the window width limits that, and
/// the maximum 1200 applies when the window is huge). A window too narrow to hold both
/// still gets the minimum rail.
pub fn clamp_rail_width(requested: f32, window_width: f32) -> f32 {
    let max = (window_width - MIN_CENTRE_WIDTH).max(MIN_RAIL_WIDTH).min(1200.0);
    if requested.is_nan() {
        return DEFAULT_RAIL_WIDTH.min(max);
    }
    requested.clamp(MIN_RAIL_WIDTH, max)
}

/// The rail width while the divider is dragged: the mouse moved `x - x0` px since the press,
/// so the rail (on the right) grows by the same amount.
pub fn dragged_width(press_x: f32, width_at_press: f32, mouse_x: f32) -> f32 {
    width_at_press - (mouse_x - press_x)
}

/// Whether a drag moved the divider enough to be remembered: a pixel or more. Jitter within
/// a pixel leaves the stored value alone.
pub fn should_save(before: f32, after: f32) -> bool {
    (after - before).abs() >= 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_width_stays_inside_both_panes_limits() {
        assert_eq!(clamp_rail_width(100.0, 1440.0), MIN_RAIL_WIDTH);
        assert_eq!(clamp_rail_width(2000.0, 1440.0), 960.0, "the centre keeps 480");
        assert_eq!(clamp_rail_width(2000.0, 4000.0), 1200.0);
        assert_eq!(clamp_rail_width(700.0, 1440.0), 700.0);
        assert_eq!(clamp_rail_width(640.0, 700.0), 360.0, "a tiny window still gets the minimum rail");
        assert_eq!(clamp_rail_width(f32::NAN, 1440.0), 640.0);
    }

    #[test]
    fn the_width_follows_the_mouse() {
        assert_eq!(dragged_width(800.0, 640.0, 760.0), 680.0, "left by 40: the rail grows");
        assert_eq!(dragged_width(800.0, 640.0, 900.0), 540.0, "right by 100: the rail shrinks");
        assert_eq!(dragged_width(800.0, 640.0, 800.0), 640.0);
    }

    #[test]
    fn only_a_real_move_is_saved() {
        assert!(!should_save(640.0, 640.0));
        assert!(!should_save(640.0, 640.9));
        assert!(should_save(640.0, 641.0));
        assert!(should_save(640.0, 600.0));
    }
}
