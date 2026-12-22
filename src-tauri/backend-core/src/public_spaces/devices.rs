//! The kind of device a wiki reader uses, read from the `User-Agent` their
//! browser sends: phone, tablet or computer, the system and the browser,
//! without versions. Only these categories are kept, never the header
//! itself: put together, its details would tell a reader apart even after
//! they clear the site's data.
//!
//! Browsers hide the model (Chrome on Android says `K`, an iPhone never says
//! which), so it is not read. Safari on an iPad says it is a Mac: the site
//! sends whether the screen is touch, which tells them apart.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Phone,
    Tablet,
    Computer,
}

impl DeviceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Phone => "Teléfono",
            Self::Tablet => "Tableta",
            Self::Computer => "Computadora",
        }
    }
}

/// What a reader reads with; a part the header does not tell is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<DeviceKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
}

/// Browsers by a mark of their own, the most specific first: Edge, Opera
/// and Samsung Internet also say `Chrome`, and every Chrome says `Safari`.
const BROWSERS: &[(&str, &str)] = &[
    ("SamsungBrowser/", "Samsung Internet"),
    ("EdgA/", "Edge"),
    ("EdgiOS/", "Edge"),
    ("Edg/", "Edge"),
    ("OPR/", "Opera"),
    ("Opera", "Opera"),
    ("FxiOS/", "Firefox"),
    ("Firefox/", "Firefox"),
    ("CriOS/", "Chrome"),
    ("Chrome/", "Chrome"),
    ("Chromium/", "Chrome"),
    ("Safari/", "Safari"),
];

/// The device behind `user_agent`; `touch` says the screen is touch.
pub fn device_of(user_agent: &str, touch: bool) -> Device {
    let has = |mark: &str| user_agent.contains(mark);
    let (kind, system) = if has("iPhone") || has("iPod") {
        (Some(DeviceKind::Phone), Some("iOS"))
    } else if has("iPad") || (has("Macintosh") && touch) {
        (Some(DeviceKind::Tablet), Some("iPadOS"))
    } else if has("Android") {
        // Android's phones say `Mobile`; its tablets do not.
        (Some(if has("Mobile") { DeviceKind::Phone } else { DeviceKind::Tablet }), Some("Android"))
    } else if has("Windows") {
        (Some(DeviceKind::Computer), Some("Windows"))
    } else if has("CrOS") {
        (Some(DeviceKind::Computer), Some("ChromeOS"))
    } else if has("Macintosh") || has("Mac OS X") {
        (Some(DeviceKind::Computer), Some("macOS"))
    } else if has("Linux") || has("X11") {
        (Some(DeviceKind::Computer), Some("Linux"))
    } else {
        (None, None)
    };
    let browser = BROWSERS.iter().find(|(mark, _)| has(mark)).map(|(_, name)| (*name).to_string());
    Device { kind, system: system.map(str::to_string), browser }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(user_agent: &str, touch: bool) -> (Option<DeviceKind>, Option<String>, Option<String>) {
        let device = device_of(user_agent, touch);
        (device.kind, device.system, device.browser)
    }

    fn some(kind: DeviceKind, system: &str, browser: &str) -> (Option<DeviceKind>, Option<String>, Option<String>) {
        (Some(kind), Some(system.into()), Some(browser.into()))
    }

    #[test]
    fn the_header_tells_the_kind_the_system_and_the_browser() {
        let android_phone = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";
        assert_eq!(read(android_phone, true), some(DeviceKind::Phone, "Android", "Chrome"));
        let android_tablet = "Mozilla/5.0 (Linux; Android 13; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        assert_eq!(read(android_tablet, true), some(DeviceKind::Tablet, "Android", "Chrome"));
        let samsung = "Mozilla/5.0 (Linux; Android 14; SM-S918B) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/25.0 Chrome/121.0.0.0 Mobile Safari/537.36";
        assert_eq!(read(samsung, true), some(DeviceKind::Phone, "Android", "Samsung Internet"));
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1";
        assert_eq!(read(iphone, true), some(DeviceKind::Phone, "iOS", "Safari"));
        let edge = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
        assert_eq!(read(edge, false), some(DeviceKind::Computer, "Windows", "Edge"));
        let firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
        assert_eq!(read(firefox, false), some(DeviceKind::Computer, "Linux", "Firefox"));
    }

    #[test]
    fn an_ipad_that_says_it_is_a_mac_is_told_by_its_touch_screen() {
        let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";
        assert_eq!(read(safari, false), some(DeviceKind::Computer, "macOS", "Safari"));
        assert_eq!(read(safari, true), some(DeviceKind::Tablet, "iPadOS", "Safari"));
    }

    #[test]
    fn an_unknown_header_tells_nothing() {
        assert_eq!(read("", false), (None, None, None));
        assert_eq!(read("curl/8.0", false), (None, None, None));
    }
}
