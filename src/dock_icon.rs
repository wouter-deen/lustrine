use objc2::{AnyThread, MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::{NSBundle, NSData, ns_string};

pub(crate) fn set_unbundled_icon() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let bundle = NSBundle::mainBundle();
    if bundle
        .objectForInfoDictionaryKey(ns_string!("CFBundleIconFile"))
        .is_some()
        || bundle
            .objectForInfoDictionaryKey(ns_string!("CFBundleIconName"))
            .is_some()
    {
        return;
    }

    let Some(icon) = embedded_icon() else {
        eprintln!("Lustrine could not decode its embedded Dock icon");
        return;
    };
    // GPUI has already created the shared application on the main thread, and the icon is non-null.
    unsafe { NSApplication::sharedApplication(main_thread).setApplicationIconImage(Some(&icon)) };
}

fn embedded_icon() -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(include_bytes!("../logos/Lustrine.icns"));
    NSImage::initWithData(NSImage::alloc(), &data)
}

#[cfg(test)]
mod tests {
    #[test]
    fn appkit_decodes_the_embedded_icon() {
        assert!(super::embedded_icon().is_some_and(|image| image.isValid()));
    }
}
