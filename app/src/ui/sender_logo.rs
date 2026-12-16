//! Small, bundled pictures for mail from recognized company domains.

use std::cell::OnceCell;
use std::rc::Rc;

use base64::Engine;
use gtk::{gdk, glib};

struct Logo {
    domain: &'static str,
    png: &'static [u8],
    texture: OnceCell<Option<gdk::Texture>>,
    uri: OnceCell<Rc<str>>,
}

impl Logo {
    const fn new(domain: &'static str, png: &'static [u8]) -> Self {
        Self {
            domain,
            png,
            texture: OnceCell::new(),
            uri: OnceCell::new(),
        }
    }
}

thread_local! {
    static LOGOS: [Logo; 4] = const { [
        Logo::new("github.com", include_bytes!("../../data/logos/senders/github.png")),
        Logo::new("figma.com", include_bytes!("../../data/logos/senders/figma.png")),
        Logo::new("google.com", include_bytes!("../../data/logos/senders/google.png")),
        Logo::new("microsoft.com", include_bytes!("../../data/logos/senders/microsoft.png")),
    ] };
}

/// Match the sender's canonical company domain. Hosted personal mailboxes such
/// as gmail.com and outlook.com return `None` in `sender_logos::domain::target`
/// and never take their provider's mark.
pub(crate) fn texture(address: &str) -> Option<gdk::Texture> {
    let target = crate::sender_logos::domain::target(address)?;
    LOGOS.with(|logos| {
        let logo = logos
            .iter()
            .find(|logo| logo.domain.eq_ignore_ascii_case(&target.domain))?;
        logo.texture
            .get_or_init(|| super::texture::here(&glib::Bytes::from_static(logo.png)))
            .clone()
    })
}

/// Same bundled mark as a `data:image/png;base64,...` URI for conversation
/// message headers.
pub(crate) fn uri(address: &str) -> Option<Rc<str>> {
    let target = crate::sender_logos::domain::target(address)?;
    LOGOS.with(|logos| {
        let logo = logos
            .iter()
            .find(|logo| logo.domain.eq_ignore_ascii_case(&target.domain))?;
        Some(Rc::clone(logo.uri.get_or_init(|| {
            Rc::from(format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(logo.png)
            ))
        })))
    })
}
