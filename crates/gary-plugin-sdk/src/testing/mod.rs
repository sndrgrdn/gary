//! Hermetic in-memory test harness, mock host, and shrinking invariant fuzzer.

mod fuzz;
mod harness;
mod mock;

pub use fuzz::{FuzzConfig, FuzzFailure, FuzzReport, FuzzStep, fuzz_plugin};
pub use harness::Harness;
pub use mock::MockHost;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Icon, MediaKeyEvent, Millis, Percent, SurfaceEvent};
    use crate::effects::Effects;
    use crate::plugin::{GaryPlugin, InvariantViolation};
    use crate::ui::{BarPill, Ui};
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn percent_contract_holds_for_arbitrary_and_hostile_floats() {
        let g = gens::tuple((
            gens::constant_from([
                -100.0_f32,
                -0.01,
                -0.0,
                0.0,
                0.25,
                0.5,
                0.999,
                1.0,
                1.01,
                100.0,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
            ]),
            gens::f32_range(-2.0..=2.0),
        ));
        property(g, |_cx, (raw, delta)| {
            let clamped = Percent::clamped(raw);
            prop_assert!(clamped.value().is_finite());
            prop_assert!((0.0..=1.0).contains(&clamped.value()));
            if raw == 0.0 {
                prop_assert_eq!(clamped.value().to_bits(), 0.0_f32.to_bits());
            }

            if raw.is_finite() && (0.0..=1.0).contains(&raw) {
                let p = Percent::new(raw).expect("valid percent");
                let stepped = p.step(delta);
                prop_assert!(stepped.value().is_finite());
                prop_assert!((0.0..=1.0).contains(&stepped.value()));
            } else {
                prop_assert_eq!(Percent::new(raw), None);
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn millis_rejects_zero_and_accepts_positive() {
        property(gens::u64_range(0..=10_000), |_cx, raw| {
            if raw == 0 {
                prop_assert_eq!(Millis::new(raw), None);
                prop_assert_eq!(Millis::from_clamped(raw).value(), 1);
            } else {
                prop_assert_eq!(Millis::new(raw).map(Millis::value), Some(raw));
                prop_assert_eq!(Millis::from_clamped(raw).value(), raw);
            }
        })
        .check();
    }

    #[test]
    fn ui_tree_rejects_empty_accessibility_label() {
        struct BadUi;
        impl GaryPlugin for BadUi {
            type State = ();
            type Event = crate::plugin::Never;
            fn id() -> &'static str {
                "test.bad-ui"
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn render(_: &(), _: &str, _: &crate::domain::Topics, ui: &mut Ui<Self::Event>) {
                ui.bar_pill(BarPill::new("   "), |ui| {
                    ui.symbol(crate::ui::Symbol::new(Icon::Clock));
                });
            }
        }

        let mut h = Harness::<BadUi>::new();
        let err = h.try_render("bar").expect_err("empty label must fail");
        assert!(err.to_string().contains("non-empty accessibility label"));
    }

    #[test]
    fn fuzz_shrinker_minimizes_two_step_bug() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        enum BugState {
            #[default]
            Idle,
            SawOpen,
            Broken,
        }

        struct BrokenPlugin;
        impl GaryPlugin for BrokenPlugin {
            type State = BugState;
            type Event = ();
            fn id() -> &'static str {
                "test.broken"
            }
            fn check_invariants(state: &BugState) -> Result<(), InvariantViolation> {
                match state {
                    BugState::Idle | BugState::SawOpen => Ok(()),
                    BugState::Broken => {
                        Err(InvariantViolation("opened then received media key".into()))
                    }
                }
            }
            fn on_surface(
                state: BugState,
                ev: SurfaceEvent,
                _: &crate::domain::Topics,
            ) -> (BugState, Effects) {
                match ev {
                    SurfaceEvent::Opened(_) => (BugState::SawOpen, Effects::none()),
                    SurfaceEvent::Closed(_) => (state, Effects::none()),
                }
            }
            fn on_media_key(
                state: BugState,
                _: MediaKeyEvent,
                _: &crate::domain::Topics,
            ) -> (BugState, Effects) {
                match state {
                    BugState::SawOpen => (BugState::Broken, Effects::none()),
                    BugState::Idle | BugState::Broken => (state, Effects::none()),
                }
            }
            fn render(_: &BugState, _: &str, _: &crate::domain::Topics, _: &mut Ui<()>) {}
        }

        let err = fuzz_plugin::<BrokenPlugin>(FuzzConfig {
            seed: 42,
            runs: 300,
            max_steps: 24,
            surfaces: &["main"],
        })
        .expect_err("fuzzer must catch BrokenPlugin");

        assert!(
            err.minimized_trace.len() <= 3,
            "expected <= 3 steps, got {err}"
        );
        assert!(err.error.contains("opened then received media key"));
    }
}
