//! Native macOS global hotkey API backed by the unified [`crate::hyperkey`] `HIDEventTap`.

pub use crate::hyperkey::{HotkeyCallback, set_global_hotkeys};

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::collections::BTreeSet;

    use gary_types::{Hotkey, Modifiers};
    use objc2_core_graphics::CGEventFlags;

    use crate::event_tap::cgflags_to_modifiers;
    use crate::hyperkey::build_hotkey_index;

    #[test]
    fn cgflags_ignores_non_modifier_flags() {
        let noisy = CGEventFlags::MaskCommand
            | CGEventFlags::MaskShift
            | CGEventFlags::MaskAlphaShift
            | CGEventFlags::MaskSecondaryFn
            | CGEventFlags::MaskNumericPad
            | CGEventFlags::MaskHelp;
        assert_eq!(
            cgflags_to_modifiers(noisy),
            Modifiers::CMD.union(Modifiers::SHIFT)
        );
        assert_eq!(
            cgflags_to_modifiers(CGEventFlags::MaskAlphaShift | CGEventFlags::MaskSecondaryFn),
            Modifiers::NONE
        );
    }

    #[test]
    fn cgflags_maps_hyper_bits_cleanly() {
        let hyper = CGEventFlags::MaskControl
            | CGEventFlags::MaskAlternate
            | CGEventFlags::MaskCommand
            | CGEventFlags::MaskSecondaryFn;
        assert_eq!(cgflags_to_modifiers(hyper), Modifiers::HYPER);
    }

    #[test]
    fn index_matches_keycode_and_exact_modifiers() {
        let cmd_space = Hotkey::parse("cmd+space").expect("parse cmd+space");
        let hyper_ret = Hotkey::parse("hyper+return").expect("parse hyper+return");
        let set: BTreeSet<Hotkey> = [cmd_space, hyper_ret].into_iter().collect();
        let index = build_hotkey_index(&set);

        assert_eq!(
            index.get(&(cmd_space.key().keycode(), Modifiers::CMD)),
            Some(&cmd_space)
        );
        assert_eq!(
            index.get(&(hyper_ret.key().keycode(), Modifiers::HYPER)),
            Some(&hyper_ret)
        );
        assert_eq!(
            index.get(&(
                cmd_space.key().keycode(),
                Modifiers::CMD.union(Modifiers::SHIFT)
            )),
            None
        );
        assert_eq!(
            index.get(&(cmd_space.key().keycode(), Modifiers::NONE)),
            None
        );
    }
}
