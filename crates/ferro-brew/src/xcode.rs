//! Apple's Xcode: which one a Mac has. Some packages are of no use without it.

use std::fs;
use std::path::{Path, PathBuf};

/// What a formula that needs it to run says it is poured only with, before the version.
pub(crate) const XCODE: &str = "xcode";

/// Where `xcode-select` writes down which one is used.
const CHOSEN: &str = "/var/db/xcode_select_link";
const USUAL: &str = "/Applications/Xcode.app/Contents/Developer";

/// The version of the Xcode of this Mac: empty when it does not say it, `None` without Xcode.
pub fn here() -> Option<String> {
    let asked = std::env::var_os("DEVELOPER_DIR").map(PathBuf::from);
    let chosen = fs::read_link(CHOSEN).ok();
    let places = [asked, chosen, Some(PathBuf::from(USUAL))];
    places.into_iter().flatten().find_map(|place| at(&place))
}

/// The version of the Xcode whose directory for developers is `developer`, or which it is.
fn at(developer: &Path) -> Option<String> {
    let mut all = developer.ancestors();
    // Apple's Command Line Tools are chosen the same way, and are in no application.
    let bundle = all.find(|path| path.extension().is_some_and(|e| e == "app"))?;
    if !bundle.join("Contents/Developer").is_dir() {
        return None;
    }
    let text = fs::read_to_string(bundle.join("Contents/version.plist")).unwrap_or_default();
    Some(crate::caskroom::plist_string(&text, "CFBundleShortVersionString").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn the_version_of_xcode_is_the_one_of_its_bundle() {
        let dir = TempDir::new("xcode");
        let bundle = dir.path().join("Xcode-16.app");
        let developer = bundle.join("Contents/Developer");
        assert_eq!(at(&developer), None);
        fs::create_dir_all(&developer).unwrap();
        assert_eq!(at(&developer).as_deref(), Some(""));
        fs::write(
            bundle.join("Contents/version.plist"),
            "<plist><dict>\n<key>CFBundleShortVersionString</key>\n<string>16.2</string>\n\
             </dict></plist>",
        )
        .unwrap();
        assert_eq!(at(&developer).as_deref(), Some("16.2"));
        assert_eq!(at(&bundle).as_deref(), Some("16.2"));
        assert_eq!(at(Path::new("/Library/Developer/CommandLineTools")), None);
    }
}
