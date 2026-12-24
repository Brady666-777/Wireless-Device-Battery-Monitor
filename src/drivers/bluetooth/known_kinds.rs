//! Devices whose kind over Bluetooth is known to be detected wrong, recognised by their name.
//!
//! Some keyboards advertise a mouse interface over Bluetooth. Over LE they send no class of device
//! and Windows often has no container category for them, so their kind comes from their HID
//! collections, where a mouse collection wins (it has to: many mice also carry a keyboard collection
//! for their macro keys). Their name is then the only thing that tells them apart.
//!
//! Each kind of name match is a `KindRule`; the devices themselves are entries in `RULES`. A new
//! device is one more entry, and a new way of matching names is one more `KindRule`.
use crate::device::DeviceKind;

/// Recognises devices by name and knows their real kind.
trait KindRule: Sync {
    /// The real kind of the device named `name` (trimmed, lowercase), or None when this rule does
    /// not cover it.
    fn kind_of(&self, name: &str) -> Option<DeviceKind>;
}

/// The rest of `name` after `brand` and at least one space, or None when it does not start so.
fn after_brand<'a>(name: &'a str, brand: &str) -> Option<&'a str> {
    let rest = name.strip_prefix(brand)?;
    rest.starts_with(' ').then(|| rest.trim_start())
}

/// Whether a brand name has to come before the model name.
enum Brand {
    /// The model name stands alone ("X87-5.0-BT1").
    None,
    /// The brand may come first ("Node 75 LP-2", "NuPhy Node 75").
    Optional(&'static str),
    /// The brand must come first: the model name alone is too common ("NuPhy Air75 V3", not "Air75").
    Required(&'static str),
}

/// Some models of a brand. A model name matches when followed by nothing, a space or a dash, so the
/// NEO80 matches "NEO80 BT2" but not "NEO800".
struct Models {
    brand: Brand,
    models: &'static [&'static str],
    kind: DeviceKind,
}

impl Models {
    fn is_model(name: &str, model: &str) -> bool {
        name.strip_prefix(model).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ') || rest.starts_with('-'))
    }
}

impl KindRule for Models {
    fn kind_of(&self, name: &str) -> Option<DeviceKind> {
        let name = match self.brand {
            Brand::None => name,
            Brand::Optional(brand) => after_brand(name, brand).unwrap_or(name),
            Brand::Required(brand) => after_brand(name, brand)?,
        };
        self.models.iter().any(|model| Self::is_model(name, model)).then_some(self.kind)
    }
}

/// Every model of a brand that makes one kind of device, except names that say otherwise.
struct WholeBrand {
    brand: &'static str,
    unless: &'static str,
    kind: DeviceKind,
}

impl KindRule for WholeBrand {
    fn kind_of(&self, name: &str) -> Option<DeviceKind> {
        let model = after_brand(name, self.brand)?;
        (!model.is_empty() && !model.contains(self.unless)).then_some(self.kind)
    }
}

static RULES: &[&dyn KindRule] = &[
    &Models { brand: Brand::Optional("nuphy"), models: &["node 75"], kind: DeviceKind::Keyboard },
    &Models {
        brand: Brand::Required("nuphy"),
        models: &["air60", "air75", "air96", "halo65", "halo75", "halo96", "field75", "gem80", "kick75"],
        kind: DeviceKind::Keyboard,
    },
    // The Retro 18 numpad (#1321).
    &Models { brand: Brand::Required("8bitdo"), models: &["retro 18"], kind: DeviceKind::Keyboard },
    // VXE X87 (#980).
    &Models { brand: Brand::None, models: &["x87"], kind: DeviceKind::Keyboard },
    // Qwertykeys NEO65 / NEO80, named "NEO65 BT2" etc.
    &Models { brand: Brand::None, models: &["neo65", "neo80"], kind: DeviceKind::Keyboard },
    // YUNZII AL80 ("YUNZII AL80 BT2": LE, no class of device, container category unknown, HID
    // collections keyboard + mouse). YUNZII sells keyboards, so the brand is taken unless the name
    // says mouse.
    &WholeBrand { brand: "yunzii", unless: "mouse", kind: DeviceKind::Keyboard },
];

/// The real kind of the device named `name`, or `detected` when it is not a known exception.
pub(super) fn correct_known_kind(name: &str, detected: DeviceKind) -> DeviceKind {
    let name = name.trim().to_ascii_lowercase();
    RULES.iter().find_map(|rule| rule.kind_of(&name)).unwrap_or(detected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nuphy_keyboards_override_incorrect_bluetooth_kind() {
        for name in [
            "X87-5.0-BT1",
            "Node 75 LP-2",
            "Node 75 LP-1",
            "NuPhy Node 75",
            "NUPHY Air75 V3",
            "NuPhy Halo75 V2",
            "NuPhy Field75",
            "NuPhy Gem80",
            "NuPhy Kick75",
            "8BitDo Retro 18 Numpad",
        ] {
            assert_eq!(correct_known_kind(name, DeviceKind::Mouse), DeviceKind::Keyboard);
            assert_eq!(correct_known_kind(name, DeviceKind::Other), DeviceKind::Keyboard);
        }
    }

    #[test]
    fn yunzii_and_neo_keyboards_override_incorrect_bluetooth_kind() {
        for name in ["YUNZII AL80 BT2", "YUNZII AL80 BT1", "YUNZII B75", "yunzii yz75", "NEO65 BT2", "NEO80 BT2", "NEO80 BT1"] {
            assert_eq!(correct_known_kind(name, DeviceKind::Mouse), DeviceKind::Keyboard);
        }
    }

    #[test]
    fn unrelated_devices_keep_their_kind() {
        for name in
            ["NuPhy Mouse", "NuPhy unknown", "Node 750", "Logitech Mouse", "Air75", "YUNZII Mouse", "Yunzii", "Yunziix", "NEO800", "Neo Mouse", "nuphyair75"]
        {
            assert_eq!(correct_known_kind(name, DeviceKind::Mouse), DeviceKind::Mouse);
        }
        assert_eq!(correct_known_kind("Other keyboard", DeviceKind::Keyboard), DeviceKind::Keyboard);
    }

    #[test]
    fn each_rule_covers_only_its_own_names() {
        let neo = Models { brand: Brand::None, models: &["neo80"], kind: DeviceKind::Keyboard };
        assert_eq!(neo.kind_of("neo80"), Some(DeviceKind::Keyboard));
        assert_eq!(neo.kind_of("neo80-bt"), Some(DeviceKind::Keyboard));
        assert_eq!(neo.kind_of("qwertykeys neo80"), None);
        let nuphy = Models { brand: Brand::Required("nuphy"), models: &["air75"], kind: DeviceKind::Keyboard };
        assert_eq!(nuphy.kind_of("nuphy  air75"), Some(DeviceKind::Keyboard));
        assert_eq!(nuphy.kind_of("air75"), None);
        let yunzii = WholeBrand { brand: "yunzii", unless: "mouse", kind: DeviceKind::Keyboard };
        assert_eq!(yunzii.kind_of("yunzii al80 bt2"), Some(DeviceKind::Keyboard));
        assert_eq!(yunzii.kind_of("yunzii mouse"), None);
    }
}
