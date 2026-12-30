use std::{str::FromStr, sync::Arc, sync::LazyLock};

use openscq30_lib::{DeviceModel, connection::ConnectionDescriptor};
use serde::Deserialize;

/// A supported Soundcore model: its `openscq30-lib` identity, how it names itself over
/// Bluetooth, and how the UI should present it.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceProfile {
    pub model: DeviceModel,
    /// Matched case-insensitively against the BlueZ-advertised device name.
    pub bluetooth_name: String,
    pub display_name: String,
    /// PNG bytes for the in-app illustration, or `None` to fall back to the generic
    /// vector-drawn placeholder.
    pub icon: Option<Arc<[u8]>>,
    /// Whether this model exposes separate `ManualNoiseCanceling`/`ManualTransparency`
    /// numeric-range settings (as the Liberty 4 Pro does), which is what the ambient-level
    /// startup repair in `device::initialize_ambient_level` writes to. Devices without
    /// these settings must not run that repair: `openscq30-lib`'s `set_setting_values`
    /// panics (`unwrap()` on `None`) when asked to write a `SettingId` the device's
    /// settings manager doesn't register, rather than returning an error. Defaults to
    /// `false` (skip the repair) for any unverified model.
    pub supports_manual_ambient_ranges: bool,
    /// Experimental/aliased models whose daily and button controls cannot be trusted
    /// (the state packet layout only partly matches the `openscq30-lib` model they are
    /// mapped to). Those controls are hidden and their writes are dropped, so only
    /// battery, ambient and equalizer are exposed. Defaults to `false`.
    pub read_only_controls: bool,
}

#[derive(Debug, Deserialize)]
struct RawCatalog {
    device: Vec<RawDeviceProfile>,
}

#[derive(Debug, Deserialize)]
struct RawDeviceProfile {
    model: String,
    bluetooth_name: String,
    display_name: String,
    icon: Option<String>,
    supports_manual_ambient_ranges: bool,
    #[serde(default)]
    read_only_controls: bool,
}

/// Device icon PNGs, named in `assets/devices.toml`'s `icon` field.
#[derive(rust_embed::RustEmbed)]
#[folder = "assets/icons/"]
struct Icons;

/// Every Soundcore model this app knows how to drive, loaded from `assets/devices.toml`.
/// `bluetooth_name` for every entry besides the Liberty 4 Pro and R60i NC is an unverified
/// guess following the `"soundcore <Product>"` convention and needs confirming against
/// real hardware.
pub static DEVICE_PROFILES: LazyLock<Vec<DeviceProfile>> = LazyLock::new(load_device_profiles);

fn load_device_profiles() -> Vec<DeviceProfile> {
    let catalog: RawCatalog = toml::from_str(include_str!("../assets/devices.toml"))
        .expect("assets/devices.toml is bundled with the app and must parse");

    catalog
        .device
        .into_iter()
        .map(|raw| {
            let model = DeviceModel::from_str(&raw.model).unwrap_or_else(|_| {
                panic!(
                    "assets/devices.toml: '{}' is not a known openscq30-lib DeviceModel",
                    raw.model
                )
            });
            let icon = raw.icon.map(|name| {
                let file = Icons::get(&name).unwrap_or_else(|| {
                    panic!("assets/devices.toml: icon '{name}' not found in assets/icons/")
                });
                Arc::from(file.data.into_owned())
            });
            DeviceProfile {
                model,
                bluetooth_name: raw.bluetooth_name,
                display_name: raw.display_name,
                icon,
                supports_manual_ambient_ranges: raw.supports_manual_ambient_ranges,
                read_only_controls: raw.read_only_controls,
            }
        })
        .collect()
}

/// Picks the descriptor that matches `profile` out of a batch returned by
/// `OpenSCQ30Session::list_devices`. The profile's expected Bluetooth name always has to match,
/// since it is what identifies the model; a configured MAC address only narrows down which
/// device of that name is used.
pub fn find_matching_descriptor(
    descriptors: &[ConnectionDescriptor],
    profile: &DeviceProfile,
    configured_mac: Option<macaddr::MacAddr6>,
) -> Option<ConnectionDescriptor> {
    descriptors
        .iter()
        .find(|descriptor| {
            descriptor
                .name
                .eq_ignore_ascii_case(&profile.bluetooth_name)
                && configured_mac.is_none_or(|mac| descriptor.mac_address == mac)
        })
        .cloned()
}

/// Whether `name` (as advertised over Bluetooth) matches any known device profile.
pub fn matches_known_profile(name: &str) -> bool {
    DEVICE_PROFILES
        .iter()
        .any(|profile| name.eq_ignore_ascii_case(&profile.bluetooth_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(name: &str, mac: &str) -> ConnectionDescriptor {
        ConnectionDescriptor {
            name: name.to_owned(),
            mac_address: mac.parse().unwrap(),
        }
    }

    fn liberty_4_pro() -> &'static DeviceProfile {
        DEVICE_PROFILES
            .iter()
            .find(|profile| profile.display_name == "Liberty 4 Pro")
            .expect("Liberty 4 Pro is registered")
    }

    #[test]
    fn matches_by_name_case_insensitively() {
        let profile = liberty_4_pro();
        let descriptors = vec![descriptor("SOUNDCORE LIBERTY 4 PRO", "AA:BB:CC:DD:EE:FF")];

        let found = find_matching_descriptor(&descriptors, profile, None);

        assert_eq!(found, Some(descriptors[0].clone()));
    }

    #[test]
    fn configured_mac_picks_between_devices_of_the_same_name() {
        let profile = liberty_4_pro();
        let configured_mac = "11:22:33:44:55:66".parse().unwrap();
        let descriptors = vec![
            descriptor("soundcore Liberty 4 Pro", "AA:BB:CC:DD:EE:FF"),
            descriptor("soundcore Liberty 4 Pro", "11:22:33:44:55:66"),
        ];

        let found = find_matching_descriptor(&descriptors, profile, Some(configured_mac));

        assert_eq!(found, Some(descriptors[1].clone()));
    }

    #[test]
    fn configured_mac_does_not_override_the_name_when_picking_a_profile() {
        let configured_mac = "11:22:33:44:55:66".parse().unwrap();
        let descriptors = vec![descriptor("soundcore Liberty 4 Pro", "11:22:33:44:55:66")];

        // Same walk as `find_target_device`: the first profile with a match wins.
        let picked = DEVICE_PROFILES.iter().find(|profile| {
            find_matching_descriptor(&descriptors, profile, Some(configured_mac)).is_some()
        });

        assert_eq!(picked, Some(liberty_4_pro()));
    }

    #[test]
    fn returns_none_when_nothing_matches() {
        let profile = liberty_4_pro();
        let descriptors = vec![descriptor("unrelated device", "AA:BB:CC:DD:EE:FF")];

        assert_eq!(find_matching_descriptor(&descriptors, profile, None), None);
    }

    #[test]
    fn recognizes_every_registered_profile_name() {
        for profile in DEVICE_PROFILES.iter() {
            assert!(matches_known_profile(&profile.bluetooth_name));
            assert!(matches_known_profile(
                &profile.bluetooth_name.to_uppercase()
            ));
        }
        assert!(!matches_known_profile("totally unrelated device"));
    }

    #[test]
    fn loads_icons_for_every_registered_profile() {
        // Experimental read-only aliases (e.g. K20i) have no artwork of their own and use
        // the generic placeholder rather than another product's picture.
        for profile in DEVICE_PROFILES
            .iter()
            .filter(|profile| !profile.read_only_controls)
        {
            assert!(
                profile.icon.is_some(),
                "{} should have an icon key wired up",
                profile.display_name
            );
        }
    }
}
