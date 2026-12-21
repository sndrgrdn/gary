//! Pure-data host effects returned from plugin state transitions.

use crate::domain::{Millis, Percent, Scope};

/// Single effect requested by a plugin transition and executed by the host runtime.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    ScreenSummon(String),
    ScreenHide(String),
    ScreenToggle(String),
    TimerAfter(Millis),
    TimerCancel(u64),
    AudioSetVolume {
        volume: Percent,
        scope: Scope,
    },
    AudioSetMuted {
        muted: bool,
        scope: Scope,
    },
    AudioSetDefaultDevice {
        id: String,
        scope: Scope,
    },
    AudioLoadAirplay,
    AudioSelectAirplay(String),
    BrightnessSet {
        level: Percent,
        display: Option<String>,
    },
    LogInfo(String),
    LogWarn(String),
    LogError(String),
}

/// Ordered list of pure-data [`Effect`]s with chainable builders.
#[must_use]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects(Vec<Effect>);

impl Effects {
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    pub fn one(effect: Effect) -> Self {
        Self(vec![effect])
    }

    pub fn into_vec(self) -> Vec<Effect> {
        self.0
    }

    #[must_use]
    pub fn as_slice(&self) -> &[Effect] {
        &self.0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(mut self, effect: Effect) -> Self {
        self.0.push(effect);
        self
    }

    pub fn push_if(mut self, cond: bool, effect: Effect) -> Self {
        if cond {
            self.0.push(effect);
        }
        self
    }

    pub fn screen_summon(self, surface: impl Into<String>) -> Self {
        self.push(Effect::ScreenSummon(surface.into()))
    }

    pub fn screen_hide(self, surface: impl Into<String>) -> Self {
        self.push(Effect::ScreenHide(surface.into()))
    }

    pub fn screen_toggle(self, surface: impl Into<String>) -> Self {
        self.push(Effect::ScreenToggle(surface.into()))
    }

    pub fn timer_after(self, delay: Millis) -> Self {
        self.push(Effect::TimerAfter(delay))
    }

    pub fn timer_cancel(self, token: u64) -> Self {
        self.push(Effect::TimerCancel(token))
    }

    pub fn audio_set_volume(self, volume: Percent, scope: Scope) -> Self {
        self.push(Effect::AudioSetVolume { volume, scope })
    }

    pub fn audio_set_muted(self, muted: bool, scope: Scope) -> Self {
        self.push(Effect::AudioSetMuted { muted, scope })
    }

    pub fn audio_set_default_device(self, id: impl Into<String>, scope: Scope) -> Self {
        self.push(Effect::AudioSetDefaultDevice {
            id: id.into(),
            scope,
        })
    }

    pub fn audio_load_airplay(self) -> Self {
        self.push(Effect::AudioLoadAirplay)
    }

    pub fn audio_select_airplay(self, name: impl Into<String>) -> Self {
        self.push(Effect::AudioSelectAirplay(name.into()))
    }

    pub fn brightness_set(self, level: Percent, display: Option<String>) -> Self {
        self.push(Effect::BrightnessSet { level, display })
    }
}

impl From<Effect> for Effects {
    fn from(effect: Effect) -> Self {
        Self::one(effect)
    }
}

impl From<Vec<Effect>> for Effects {
    fn from(effects: Vec<Effect>) -> Self {
        Self(effects)
    }
}
