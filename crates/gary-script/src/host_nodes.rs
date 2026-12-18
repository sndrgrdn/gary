//! Custom Rune `HostNode`s exposed to plugin TSX (`<sf-symbol>`, `<material>`, `<divider>`).

use std::sync::Arc;

use rune::{Image, SurfaceFit, SystemMaterial, el};
use rune_psychoscript::HostNode;

/// Platform-provided rasterizer/cache for SF Symbols (supplied by `gary-macos` in production,
/// or a mock/stub in cross-platform headless tests).
pub trait SymbolProvider: Send + Sync + 'static {
    fn resolve(&self, name: &str, size: f32) -> Option<Image>;
}

/// Builds Gary's standard custom `HostNode`s for plugin TSX rendering.
#[must_use]
pub fn build_host_nodes(symbols: Option<Arc<dyn SymbolProvider>>) -> Vec<HostNode> {
    let sf_symbol = HostNode::new("sf-symbol", move |args| {
        let name = args.string("name").unwrap_or("questionmark.circle");
        let size = args.number("size").unwrap_or(14.0).clamp(4.0, 256.0) as f32;
        if let Some(ref provider) = symbols
            && let Some(img) = provider.resolve(name, size)
        {
            return Ok(el()
                .size(size, size)
                .pixels_fit(img.pixels(), SurfaceFit::Fit));
        }
        Ok(el().size(size, size))
    });

    let material = HostNode::new("material", |args| {
        let kind = match args.string("kind").unwrap_or("glass") {
            "sidebar" => SystemMaterial::Sidebar,
            "popover" => SystemMaterial::Popover,
            "blur" | "backdrop" => SystemMaterial::Backdrop,
            _ => SystemMaterial::Glass,
        };
        let mut node = el().system_material(kind);
        if let Some(radius) = args.number("radius") {
            node = node.clip_rounded(radius.max(0.0) as f32);
        }
        Ok(node)
    });

    let divider = HostNode::new("divider", |args| {
        let vertical = args.flag("vertical");
        let thickness = args.number("thickness").unwrap_or(1.0).clamp(0.5, 16.0) as f32;
        if vertical {
            Ok(el().w(thickness).h_full())
        } else {
            Ok(el().w_full().h(thickness))
        }
    });

    vec![sf_symbol, material, divider]
}
