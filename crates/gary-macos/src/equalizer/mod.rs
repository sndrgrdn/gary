//! System-wide CoreAudio process tap and RBJ biquad parametric equalizer.

mod dsp;
mod tap;

pub(crate) use tap::reconcile_on_audio_change;
pub use tap::{current_equalizer, set_equalizer};
