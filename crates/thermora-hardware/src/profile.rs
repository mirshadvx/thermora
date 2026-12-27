use std::fs;
use std::path::Path;

#[derive(Debug, Default)]
pub struct SystemIdentity {
    pub vendor: Option<String>,
    pub product_name: Option<String>,
    pub board_name: Option<String>,
    pub bios_version: Option<String>,
    pub driver_srcversion: Option<String>,
    pub forced_fan_control: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    HpVictus8dd0Candidate,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlBlocker {
    IdentityIncomplete,
    UnrecognizedHardware,
    DriverIdentityMissing,
    ForcedSupportEnabled,
    ForcedSupportUnknown,
    DriverBuildUnverified,
    ControlProtocolUnverified,
    AutomaticRecoveryUnverified,
    FirmwareFailsafeUnverified,
    SafeFanLimitsUnverified,
}

#[derive(Debug)]
pub struct ProfileReport {
    pub identity: SystemIdentity,
    pub profile: ProfileKind,
    pub warnings: Vec<String>,
    blockers: Vec<ControlBlocker>,
}

impl ProfileReport {
    pub fn blockers(&self) -> &[ControlBlocker] {
        &self.blockers
    }
}

fn read_optional(path: &Path, warnings: &mut Vec<String>) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let value = raw.trim();

            if value.is_empty() {
                warnings.push(format!("{}: empty value", path.display()));

                None
            } else {
                Some(value.to_string())
            }
        }

        Err(err) => {
            warnings.push(format!("{}: {err}", path.display()));

            None
        }
    }
}

fn parse_bool_parameter(raw: &str) -> Option<bool> {
    match raw.trim() {
        "Y" | "y" | "1" => Some(true),
        "N" | "n" | "0" => Some(false),
        _ => None,
    }
}

pub fn identify_system(sys_root: &Path) -> ProfileReport {
    let mut warnings = Vec::new();

    let dmi = sys_root.join("class/dmi/id");
    let module = sys_root.join("module/hp_wmi");

    let mut identity = SystemIdentity {
        vendor: read_optional(&dmi.join("sys_vendor"), &mut warnings),
        product_name: read_optional(&dmi.join("product_name"), &mut warnings),
        board_name: read_optional(&dmi.join("board_name"), &mut warnings),
        bios_version: read_optional(&dmi.join("bios_version"), &mut warnings),
        ..SystemIdentity::default()
    };

    let is_hp = identity.vendor.as_deref().is_some_and(|vendor| {
        vendor.eq_ignore_ascii_case("HP") || vendor.eq_ignore_ascii_case("Hewlett-Packard")
    });

    let profile = if is_hp && identity.board_name.as_deref() == Some("8DD0") {
        ProfileKind::HpVictus8dd0Candidate
    } else {
        ProfileKind::Unknown
    };

    if profile == ProfileKind::HpVictus8dd0Candidate || module.exists() {
        identity.driver_srcversion = read_optional(&module.join("srcversion"), &mut warnings);

        let parameter = module.join("parameters/force_fan_control_support");

        if let Some(raw) = read_optional(&parameter, &mut warnings) {
            identity.forced_fan_control = parse_bool_parameter(&raw);

            if identity.forced_fan_control.is_none() {
                warnings.push(format!(
                    "{}: unrecognized boolean {raw:?}",
                    parameter.display()
                ));
            }
        }
    }

    let blockers = evaluate_blockers(&identity, profile);

    ProfileReport {
        identity,
        profile,
        warnings,
        blockers,
    }
}

fn evaluate_blockers(identity: &SystemIdentity, profile: ProfileKind) -> Vec<ControlBlocker> {
    let mut blockers = Vec::new();

    if identity.vendor.is_none()
        || identity.board_name.is_none()
        || identity.bios_version.is_none()
        || identity.product_name.is_none()
    {
        blockers.push(ControlBlocker::IdentityIncomplete);
    }

    if profile == ProfileKind::Unknown {
        blockers.push(ControlBlocker::UnrecognizedHardware);
    }

    if profile == ProfileKind::HpVictus8dd0Candidate {
        if identity.driver_srcversion.is_none() {
            blockers.push(ControlBlocker::DriverIdentityMissing);
        }

        match identity.forced_fan_control {
            Some(true) => {
                blockers.push(ControlBlocker::ForcedSupportEnabled);
            }

            None => {
                blockers.push(ControlBlocker::ForcedSupportUnknown);
            }

            Some(false) => {}
        }
    }

    blockers.extend([
        ControlBlocker::DriverBuildUnverified,
        ControlBlocker::ControlProtocolUnverified,
        ControlBlocker::AutomaticRecoveryUnverified,
        ControlBlocker::FirmwareFailsafeUnverified,
        ControlBlocker::SafeFanLimitsUnverified,
    ]);

    blockers
}

#[cfg(test)]
mod tests {
    use super::*;

    use tempfile::{TempDir, tempdir};

    fn put(root: &Path, relative: &str, value: &str) {
        let path = root.join(relative);

        fs::create_dir_all(path.parent().unwrap()).unwrap();

        fs::write(path, value).unwrap();
    }

    fn hp_fixture(board: &str, forced: &str) -> TempDir {
        let root = tempdir().unwrap();

        put(root.path(), "class/dmi/id/sys_vendor", "HP\n");
        put(
            root.path(),
            "class/dmi/id/product_name",
            "Victus test laptop\n",
        );
        put(root.path(), "class/dmi/id/board_name", board);
        put(root.path(), "class/dmi/id/bios_version", "F.11\n");
        put(
            root.path(),
            "module/hp_wmi/srcversion",
            "MOCK_DRIVER_VERSION\n",
        );
        put(
            root.path(),
            "module/hp_wmi/parameters/force_fan_control_support",
            forced,
        );

        root
    }

    #[test]
    fn recognizes_hp_board_candidate() {
        let root = hp_fixture("8DD0\n", "N\n");

        let report = identify_system(root.path());

        assert_eq!(report.profile, ProfileKind::HpVictus8dd0Candidate);

        assert_eq!(report.identity.board_name.as_deref(), Some("8DD0"));
    }

    #[test]
    fn rejects_unknown_board_profile() {
        let root = hp_fixture("UNKNOWN\n", "N\n");

        let report = identify_system(root.path());

        assert_eq!(report.profile, ProfileKind::Unknown);

        assert!(
            report
                .blockers()
                .contains(&ControlBlocker::UnrecognizedHardware)
        );
    }

    #[test]
    fn detects_forced_control_support() {
        let root = hp_fixture("8DD0\n", "Y\n");

        let report = identify_system(root.path());

        assert_eq!(report.identity.forced_fan_control, Some(true));

        assert!(
            report
                .blockers()
                .contains(&ControlBlocker::ForcedSupportEnabled)
        );
    }

    #[test]
    fn handles_unknown_boolean_parameter() {
        let root = hp_fixture("8DD0\n", "invalid");

        let report = identify_system(root.path());

        assert_eq!(report.identity.forced_fan_control, None);

        assert!(
            report
                .blockers()
                .contains(&ControlBlocker::ForcedSupportUnknown)
        );
    }

    #[test]
    fn handles_missing_system_identity() {
        let root = tempdir().unwrap();

        let report = identify_system(root.path());

        assert_eq!(report.profile, ProfileKind::Unknown);

        assert!(
            report
                .blockers()
                .contains(&ControlBlocker::IdentityIncomplete)
        );
    }

    #[test]
    fn recognized_profile_remains_blocked() {
        let root = hp_fixture("8DD0\n", "N\n");

        let report = identify_system(root.path());

        assert!(
            report
                .blockers()
                .contains(&ControlBlocker::AutomaticRecoveryUnverified)
        );

        assert!(
            report
                .blockers()
                .contains(&ControlBlocker::SafeFanLimitsUnverified)
        );
    }
}
