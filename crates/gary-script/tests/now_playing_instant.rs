#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::rc::Rc;

use gary_config::{Palette, Theme};
use gary_script::{HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::{PluginId, PluginKind, SlotKey, Topic};
use rune::{Env, Runtime};

const WIDGET_TSX: &str = r##"
const state = require("@gary/state");
let active = false;
let label = "";

function onUpdate(v: any) {
  active = Boolean(v && v.playing);
  label = v && typeof v.title === "string" ? v.title : "";
}
state.signals["nowplaying"].Connect(onUpdate);

export function render() {
  if (!active) return null;
  return (
    <row key="np.bar" h={22} px={7} gap={6} align="center">
      <sf-symbol name="music.note" size={13.5} color="#ffffff" />
      <text size={12.5} color="#ffffff" noWrap>{label}</text>
    </row>
  );
}
"##;

#[test]
fn bar_widget_tx_instant_has_zero_fade_or_layout_spring_on_show_and_hide() {
    let slot = SlotKey::new(
        PluginId::parse("user.np-instant").expect("id"),
        PluginKind::BarWidget,
    );
    let topic = Topic::parse("nowplaying").expect("topic");
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: Default::default(),
        subscribed_topics: [topic.clone()].into_iter().collect(),
        bridge,
        capabilities: None,
    };
    let sources =
        precompile_sources("widget.tsx", &[("widget.tsx", WIDGET_TSX)]).expect("precompile");
    let vm = Rc::new(PluginVm::start(
        slot,
        sources,
        binder,
        None,
        PluginVmConfig::default(),
    ));
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

    fn view(state: &(Rc<PluginVm>, u64), cx: &mut rune::Cx<(Rc<PluginVm>, u64)>) -> rune::El {
        let _ = state.1;
        rune::row()
            .key("bar")
            .w(400.0)
            .h(32.0)
            .child(state.0.view(cx))
    }

    let mut rt = Runtime::new(
        (Rc::clone(&vm), 0u64),
        view,
        (400.0, 32.0),
        Env::new(true, 2.0),
    );
    let mut tx = gary_script::Tx::default();

    assert!(!rt.frame(0.0));
    assert!(rt.elements().iter().all(|e| e.text.is_none()));

    assert!(vm.deliver_topic(
        &topic,
        &serde_json::json!({ "playing": true, "title": "Song" })
    ));
    vm.poll(0.016, &mut tx);
    rt.update(|s, t| {
        s.1 += 1;
        t.instant();
    });
    assert!(!rt.frame(0.016), "show must not animate");
    let label = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Song"))
        .expect("label must be present on frame 1");
    assert!((label.opacity - 1.0).abs() < 1e-4 && (label.layer_opacity - 1.0).abs() < 1e-4);
    assert!(
        label.rect[2] > 20.0,
        "label must reach full width on frame 1"
    );

    assert!(vm.deliver_topic(
        &topic,
        &serde_json::json!({ "playing": false, "title": "Song" })
    ));
    vm.poll(0.032, &mut tx);
    rt.update(|s, t| {
        s.1 += 1;
        t.instant();
    });
    assert!(!rt.frame(0.016), "hide must not animate");
    assert!(
        rt.elements().iter().all(|e| e.text.is_none()),
        "label must be gone on frame 1"
    );
}
