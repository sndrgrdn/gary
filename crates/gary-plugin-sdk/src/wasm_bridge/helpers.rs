//! Pure host-boundary sanitization and conversion helpers tested natively and on `wasm32`.

#[cfg(any(test, target_arch = "wasm32"))]
use crate::plugin::Input;

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn sanitize_scroll_dy(dy: f32) -> f32 {
    if !dy.is_finite() || dy == 0.0 {
        0.0
    } else {
        dy
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn unit_effect<E>(res: Result<(), String>) -> Option<Input<E>> {
    res.err().map(Input::EffectFailed)
}

#[cfg(any(test, target_arch = "wasm32"))]
macro_rules! map_enum {
    ($vis:vis $fn_name:ident: $src:ty => $dst:ty { $($variant:ident),+ $(,)? }) => {
        $vis const fn $fn_name(value: $src) -> $dst {
            type Src = $src;
            type Dst = $dst;
            match value {
                $( Src::$variant => Dst::$variant, )+
            }
        }
    };
}

#[cfg(target_arch = "wasm32")]
pub(crate) use map_enum;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::TimerToken;
    use tear_pbt::prelude::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum SampleA {
        First,
        Second,
        Third,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum SampleB {
        First,
        Second,
        Third,
    }

    map_enum!(a_to_b: SampleA => SampleB { First, Second, Third });
    map_enum!(b_to_a: SampleB => SampleA { First, Second, Third });

    #[tear_pbt::test]
    fn sanitize_scroll_dy_always_returns_finite_and_preserves_finite_nonzero() {
        let g = gens::one_of([
            gens::constant_from([
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                -0.0_f32,
                0.0_f32,
                -100.0,
                -1.0,
                -0.001,
                0.001,
                1.0,
                100.0,
            ]),
            gens::f32_range(-1_000.0..=1_000.0),
        ]);
        property(g, |_cx, raw| {
            let clean = sanitize_scroll_dy(raw);
            prop_assert!(clean.is_finite());
            if !raw.is_finite() || raw == 0.0 {
                prop_assert_eq!(clean.to_bits(), 0.0_f32.to_bits());
            } else {
                prop_assert_eq!(clean.to_bits(), raw.to_bits());
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn unit_effect_maps_ok_to_none_and_err_to_effect_failed() {
        let g = gens::option(gens::string().min_len(0).max_len(32));
        property(g, |_cx, maybe_err| {
            let res: Result<(), String> = match maybe_err.clone() {
                None => Ok(()),
                Some(msg) => Err(msg),
            };
            let mapped = unit_effect::<()>(res);
            prop_assert_eq!(mapped, maybe_err.map(Input::EffectFailed));
        })
        .check();
    }

    #[tear_pbt::test]
    fn timer_token_bridge_rejects_zero_and_roundtrips_nonzero() {
        property(gens::u64_range(0..=10_000), |_cx, raw| {
            if raw == 0 {
                prop_assert_eq!(TimerToken::new(raw), None);
            } else {
                let tok = TimerToken::new(raw).expect("non-zero token");
                prop_assert_eq!(tok.get(), raw);
                prop_assert_eq!(tok.to_string(), raw.to_string());
            }
        })
        .check();
    }

    #[test]
    fn map_enum_roundtrips_all_variants() {
        for v in [SampleA::First, SampleA::Second, SampleA::Third] {
            assert_eq!(b_to_a(a_to_b(v)), v);
        }
    }
}
