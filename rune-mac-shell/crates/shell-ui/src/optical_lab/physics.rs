//! Momentum-inheriting `OpticalSpring1D`, asymptotic Apple rubber-band damping, `Auto Flick`
//! synthetic gesture injector, and `2.5s @ 120Hz` Dual-Spring Oscilloscope with strict
//! zero-idle-redraw settling (`|val - target| < 0.0005 && |vel| < 0.005`).

mod free_lens;
mod oscilloscope;
mod spring;

pub use free_lens::{
    AutoJellyTossSequence, FREE_LENS_ANCHOR_ORB_CENTER_DIP, FREE_LENS_ANCHOR_ORB_RADIUS_DIP,
    FREE_LENS_ROAM_LIMIT_DIP, FreeLensJelly2D,
};
pub use oscilloscope::{
    AutoFlickSequence, DualSpringOscilloscope, OSCILLOSCOPE_CAPACITY, OSCILLOSCOPE_HZ,
    OSCILLOSCOPE_WINDOW_SECS, OscilloscopeSample,
};
pub use spring::{
    OpticalSpring1D, REDUCE_MOTION_SNAP_SECS, SPRING_SETTLE_POS_EPS, SPRING_SETTLE_VEL_EPS,
    rubber_band_asymptotic,
};
