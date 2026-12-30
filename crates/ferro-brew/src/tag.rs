//! The tags of Homebrew's bottles: `arm64_tahoe`, `sonoma` (an Intel Mac),
//! `x86_64_linux`, `arm64_linux`.

use std::fmt;

use ferro_model::{Arch, Os, Platform};

/// The versions of macOS Homebrew publishes for: name and major version.
pub const MACOS: [(&str, u32); 7] = [
    ("golden_gate", 27),
    ("tahoe", 26),
    ("sequoia", 15),
    ("sonoma", 14),
    ("ventura", 13),
    ("monterey", 12),
    ("big_sur", 11),
];

/// The major version of a macOS, by the name Homebrew gives it.
pub fn macos_major(name: &str) -> Option<u32> {
    MACOS.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// The system a catalog is for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tag(String);

impl Tag {
    /// The tag of `platform`; on macOS, `version` is what `sw_vers` says
    /// (`26.1`). A macOS newer than those known here takes the newest catalog.
    pub fn of(platform: Platform, version: Option<&str>) -> Option<Tag> {
        let arch = match platform.arch {
            Arch::Aarch64 => "arm64_",
            Arch::X86_64 => "",
        };
        match platform.os {
            Os::Linux => Some(Tag(match platform.arch {
                Arch::Aarch64 => "arm64_linux".to_owned(),
                Arch::X86_64 => "x86_64_linux".to_owned(),
            })),
            Os::Macos => {
                let mut parts = version?.trim().split('.');
                let major: u32 = parts.next()?.parse().ok()?;
                // macOS 11 says 10.16 to old programs.
                let major = match major {
                    10 if parts.next() == Some("16") => 11,
                    major => major,
                };
                MACOS
                    .iter()
                    .find(|(_, known)| *known <= major)
                    .map(|(name, _)| Tag(format!("{arch}{name}")))
            }
        }
    }

    /// Every system Homebrew publishes for, the newest macOS first.
    pub fn all() -> impl Iterator<Item = Tag> {
        let macs = MACOS
            .iter()
            .flat_map(|(name, _)| [format!("arm64_{name}"), (*name).to_owned()]);
        let linux = ["x86_64_linux", "arm64_linux"].map(str::to_owned);
        macs.chain(linux).map(Tag)
    }

    /// The tag written so, when Homebrew publishes for it.
    pub fn parse(text: &str) -> Option<Tag> {
        Tag::all().find(|tag| tag.0 == text)
    }

    pub fn platform(&self) -> Platform {
        let os = match self.is_linux() {
            true => Os::Linux,
            false => Os::Macos,
        };
        let arch = match self.0.starts_with("arm64_") {
            true => Arch::Aarch64,
            false => Arch::X86_64,
        };
        Platform::new(os, arch)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_linux(&self) -> bool {
        self.0.ends_with("_linux")
    }

    pub fn is_intel_mac(&self) -> bool {
        !self.is_linux() && !self.0.starts_with("arm64_")
    }

    /// The major version of macOS it names.
    pub fn macos(&self) -> Option<u32> {
        macos_major(self.0.strip_prefix("arm64_").unwrap_or(&self.0))
    }

    /// The prefix, longer than the usual one, where Homebrew builds what has its paths compiled
    /// in, to leave room for others.
    pub fn padded_prefix(&self) -> Option<String> {
        let arch = match self.platform().arch {
            _ if self.is_intel_mac() => return None,
            Arch::Aarch64 => "arm64",
            Arch::X86_64 => "x86_64",
        };
        let usual = self.default_prefix();
        Some(format!("{:_<64}", format!("{usual}/.brew-padded-{arch}")))
    }

    /// Where Homebrew installs by default on this system: some bottles work only
    /// there.
    pub fn default_prefix(&self) -> &'static str {
        if self.is_linux() {
            "/home/linuxbrew/.linuxbrew"
        } else if self.0.starts_with("arm64_") {
            "/opt/homebrew"
        } else {
            "/usr/local"
        }
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_has_a_tag() {
        let mac = Platform::new(Os::Macos, Arch::Aarch64);
        let intel = Platform::new(Os::Macos, Arch::X86_64);
        let tag = |p, v| Tag::of(p, v).map(|t| t.to_string());
        assert_eq!(tag(mac, Some("26.1")).as_deref(), Some("arm64_tahoe"));
        assert_eq!(tag(mac, Some("15.7.2\n")).as_deref(), Some("arm64_sequoia"));
        assert_eq!(tag(intel, Some("14.0")).as_deref(), Some("sonoma"));
        assert_eq!(tag(intel, Some("10.16")).as_deref(), Some("big_sur"));
        // Newer than any known: the newest one.
        assert_eq!(tag(mac, Some("31.0")).as_deref(), Some("arm64_golden_gate"));
        assert_eq!(tag(mac, Some("10.15.7")), None);
        assert_eq!(tag(mac, None), None);
        let linux = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        assert_eq!(linux.as_str(), "x86_64_linux");
        assert_eq!(linux.default_prefix(), "/home/linuxbrew/.linuxbrew");
        assert_eq!(linux.macos(), None);
        assert_eq!(Tag("arm64_sequoia".into()).macos(), Some(15));
        assert_eq!(
            Tag::parse("arm64_linux").unwrap().platform().arch,
            Arch::Aarch64
        );
        assert_eq!(Tag::parse("sonoma").unwrap().platform(), intel);
        assert_eq!(Tag::parse("arm64_tahoe").unwrap().platform(), mac);
        assert_eq!(Tag::parse("linux"), None);
        let padded = |tag: &str| Tag::parse(tag).unwrap().padded_prefix();
        assert_eq!(
            padded("arm64_tahoe").as_deref(),
            Some("/opt/homebrew/.brew-padded-arm64________________________________")
        );
        assert_eq!(
            padded("x86_64_linux").as_deref(),
            Some("/home/linuxbrew/.linuxbrew/.brew-padded-x86_64__________________")
        );
        assert_eq!(padded("sonoma"), None);
    }
}
