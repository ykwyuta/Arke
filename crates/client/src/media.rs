//! HTML media is positioned by GPUI's actual layout bounds; controls and audio stay in-browser.
use gpui::{canvas, div, prelude::*, px};
use wasm_bindgen::JsCast as _;

pub(crate) struct Player(web_sys::HtmlMediaElement);
impl Player {
    pub(crate) fn new(path: &str, video: bool) -> Result<Self, String> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or("Document is unavailable")?;
        let element = document
            .create_element(if video { "video" } else { "audio" })
            .map_err(|e| format!("{e:?}"))?
            .dyn_into::<web_sys::HtmlMediaElement>()
            .map_err(|_e| "Media controls are unavailable")?;
        element.set_controls(true);
        element.set_preload("metadata");
        element.set_src(&format!(
            "/api/media?path={}",
            js_sys::encode_uri_component(path)
        ));
        element
            .set_attribute("aria-label", "Arke media preview")
            .map_err(|e| format!("{e:?}"))?;
        element
            .set_attribute(
                "style",
                "position:fixed;display:block;z-index:5;background:#101010;object-fit:contain",
            )
            .map_err(|e| format!("{e:?}"))?;
        document
            .body()
            .ok_or("Document has no body")?
            .append_child(&element)
            .map_err(|e| format!("{e:?}"))?;
        Ok(Self(element))
    }
    pub(crate) fn element(&self) -> gpui::Div {
        let media = self.0.clone();
        div().h(px(260.)).w_full().child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| {
                    let style = media.style();
                    for (name, value) in [
                        ("left", f32::from(bounds.origin.x)),
                        ("top", f32::from(bounds.origin.y)),
                        ("width", f32::from(bounds.size.width)),
                        ("height", f32::from(bounds.size.height)),
                    ] {
                        let _ = style.set_property(name, &format!("{}px", value.max(0.)));
                    }
                },
            )
            .size_full(),
        )
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.pause();
        let _ = self.0.remove_attribute("src");
        self.0.load();
        self.0.remove();
    }
}
