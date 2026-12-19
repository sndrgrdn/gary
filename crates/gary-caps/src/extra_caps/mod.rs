//! Host module bindings for desktop, hardware, media, vision, network, and subprocess
//! capabilities.

mod media;
mod system;

pub(crate) use media::{
    bind_apps, bind_audio, bind_bluetooth, bind_colorpicker, bind_nowplaying, bind_vision,
    bind_wallpaper,
};
pub(crate) use system::{
    bind_calendar, bind_exec, bind_network, bind_notify, bind_paste, bind_power, bind_tray,
    bind_wifi,
};
