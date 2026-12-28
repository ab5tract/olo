//! Use the kit's RGB editor in any OTalk app. File and palette operations
//! stay with the installed terminal provider.

use super::*;

pub(super) fn rgb(n: &Node, available: f32, cx: &mut Cx<Window>) -> Element {
    let Some(hex) = n.string("color").strip_prefix('#').filter(|v| v.len() == 6 || v.len() == 8) else { return div().hidden() };
    let Some([r, g, b, a]) = u32::from_str_radix(hex, 16).ok().map(|v| if hex.len() == 6 { (v << 8) | 255 } else { v }).map(u32::to_be_bytes) else {
        return div().hidden();
    };
    let key = n.key.clone();
    let width = (available - 96. - m::SPACING).clamp(40., 260.);
    olo_kit::widgets::ColorControl::new(key.clone(), [r, g, b])
        .ramp_width(width)
        .enabled(n.callbacks.contains_key("change") && !n.flag("disabled"))
        .on_change(cx.listener(move |w: &mut Window, rgb: &[u8; 3], cx| {
            let [r, g, b] = *rgb;
            let value = if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") };
            w.invoke(&key, "change", vec![value.into()], cx);
        }))
        .build(cx)
}
