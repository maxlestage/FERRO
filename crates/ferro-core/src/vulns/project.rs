//! Which project a package is the package of, for a database of vulnerabilities: the
//! repository of its sources, or its name in the registry of its language. Getting it
//! wrong would show the vulnerabilities of somebody else, so nothing is guessed from
//! a name alone: it is an address the catalog gives, a rule about the place the sources
//! are downloaded from, or the table below, checked one by one.

use serde::{Deserialize, Serialize};

/// A project, as OSV names it: an ecosystem and a name in it (`GIT` and the address of
/// a repository, `crates.io` and `ripgrep`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Project {
    pub ecosystem: String,
    pub name: String,
}

/// The ecosystem of the repositories.
pub const GIT: &str = "GIT";

impl Project {
    fn new(ecosystem: &str, name: &str) -> Project {
        Project {
            ecosystem: ecosystem.to_owned(),
            name: name.to_owned(),
        }
    }

    fn repository(place: &str) -> Project {
        Project::new(GIT, &format!("https://{place}"))
    }

    /// An entry of the tables: `github.com/curl/curl`, `Go:stdlib`.
    fn of_table(text: &str) -> Project {
        match text.split_once(':') {
            Some((ecosystem, name)) => Project::new(ecosystem, name),
            None => Project::repository(text),
        }
    }

    /// What people read: `github.com/curl/curl`, `crates.io ripgrep`.
    pub fn shown(&self) -> String {
        if self.ecosystem == GIT {
            place(&self.name)
        } else {
            format!("{} {}", self.ecosystem, self.name)
        }
    }

    /// The last part of its name: what its tags may start with (`curl-8_10_0`).
    pub fn short(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }

    /// The names it must be asked under. OSV tells `GNOME` from `gnome`, and has entries
    /// under both; and an entry about two repositories may be found by one alone.
    pub fn asked(&self) -> Vec<Project> {
        let mut names = vec![self.clone()];
        if self.ecosystem == GIT {
            let lower = Project::new(GIT, &self.name.to_lowercase());
            if lower != *self {
                names.push(lower);
            }
            let place = place(&self.name);
            if let Some((_, through)) = THROUGH.iter().find(|(name, _)| *name == place) {
                names.extend(through.split(' ').map(Project::repository));
            }
        }
        names
    }
}

/// An address of a repository without what does not count to compare it.
pub fn place(address: &str) -> String {
    let address = address.split_once("://").map_or(address, |(_, rest)| rest);
    let address = address.trim_end_matches('/');
    let address = address.strip_suffix(".git").unwrap_or(address);
    address.to_lowercase()
}

/// The forges whose addresses contain the one of the repository.
const FORGES: [&str; 6] = [
    "codeberg.org",
    "github.com",
    "gitlab.com",
    "gitlab.freedesktop.org",
    "gitlab.gnome.org",
    "invent.kde.org",
];

/// The host and the path of an address, without what follows them.
fn parts(address: &str) -> Option<(String, &str)> {
    // A page kept by the Web Archive is the page of the project.
    let address = match address.split_once("://web.archive.org/web/") {
        Some((_, kept)) => kept.split_once('/')?.1,
        None => address,
    };
    let (scheme, rest) = address.split_once("://")?;
    if !matches!(scheme, "https" | "http" | "git") {
        return None;
    }
    let (host, path) = rest.split_once('/')?;
    Some((host.to_lowercase(), path.split('#').next()?))
}

/// The repository an address is in: `https://github.com/curl/curl/releases/…` is in
/// `github.com/curl/curl`.
fn repository(address: &str) -> Option<Project> {
    let (host, path) = parts(address)?;
    if !FORGES.contains(&host.as_str()) {
        return None;
    }
    let path = path.split('?').next()?;
    let repository = if matches!(host.as_str(), "github.com" | "codeberg.org") {
        let mut names = path.split('/').filter(|name| !name.is_empty());
        format!("{}/{}", names.next()?, names.next()?)
    } else {
        // Groups may be in groups: the repository ends where its pages start.
        if path.starts_with("-/") || path.starts_with("api/") {
            return None;
        }
        let end = ["/-/", "/uploads/", "/wikis/"]
            .iter()
            .filter_map(|page| path.find(page))
            .min();
        path[..end.unwrap_or(path.len())]
            .trim_end_matches('/')
            .to_owned()
    };
    let repository = repository.strip_suffix(".git").unwrap_or(&repository);
    if !repository.contains('/') || repository.split('/').any(|name| name.starts_with('.')) {
        return None;
    }
    // GitHub does not tell capitals apart, OSV does: it has them all in small letters.
    Some(Project::repository(&if host == "github.com" {
        format!("{host}/{}", repository.to_lowercase())
    } else {
        format!("{host}/{repository}")
    }))
}

/// `name-1.2.3.tar.gz` without its version.
fn before_version(file: &str) -> Option<&str> {
    let end = file
        .match_indices('-')
        .find(|(at, _)| file[at + 1..].starts_with(|c: char| c.is_ascii_digit()))?
        .0;
    Some(&file[..end]).filter(|name| !name.is_empty())
}

/// A project of Apache has a directory, and in it its sources beside those of others,
/// which have versions of their own (`tomcat` and `tomcat-connectors`).
fn apache(directory: &str, file: &str) -> Vec<Project> {
    let name = before_version(file).unwrap_or("");
    if name.is_empty() || name.strip_prefix("apache-").unwrap_or(name) != directory {
        return Vec::new();
    }
    let directory = directory.to_lowercase();
    vec![Project::repository(&format!(
        "github.com/apache/{directory}"
    ))]
}

/// Whether an address is the one of a part of a repository, with a version of its own:
/// its tag has the directory of that part (`cmd/protoc-gen-go-grpc/v1.6.2`).
fn is_part(address: &str) -> bool {
    let tag = address.split_once("/archive/refs/tags/");
    tag.and_then(|(_, tag)| tag.split_once('/'))
        .is_some_and(|(directory, _)| !directory.eq_ignore_ascii_case("release"))
}

/// What the place its sources are downloaded from says of a project.
fn by_host(address: &str) -> Vec<Project> {
    let Some((host, path)) = parts(address) else {
        return Vec::new();
    };
    let names: Vec<&str> = path.split('/').collect();
    let file = names.last().copied().unwrap_or("");
    match (host.as_str(), names.as_slice()) {
        ("files.pythonhosted.org", _) => before_version(file)
            .map(|name| {
                let name = name.to_lowercase().replace(['_', '.'], "-");
                Project::new("PyPI", &name)
            })
            .into_iter()
            .collect(),
        ("registry.npmjs.org", [scope, name, "-", _]) if scope.starts_with('@') => {
            vec![Project::new("npm", &format!("{scope}/{name}"))]
        }
        ("registry.npmjs.org", [name, "-", _]) => vec![Project::new("npm", name)],
        ("static.crates.io", ["crates", name, _]) => vec![Project::new("crates.io", name)],
        ("download.gnome.org", ["sources", name, _, _]) => vec![
            Project::repository(&format!("gitlab.gnome.org/GNOME/{name}")),
            Project::repository(&format!("github.com/gnome/{}", name.to_lowercase())),
        ],
        ("xorg.freedesktop.org" | "www.x.org", [.., "individual", "lib", _]) => {
            before_version(file)
                .map(|name| {
                    let name = name.to_lowercase();
                    Project::repository(&format!("gitlab.freedesktop.org/xorg/lib/{name}"))
                })
                .into_iter()
                .collect()
        }
        ("www.apache.org", ["dyn", script, .., _]) => {
            apache(script.strip_prefix("closer.lua?path=").unwrap_or(""), file)
        }
        ("archive.apache.org", ["dist", name, .., _]) => apache(name, file),
        _ => Vec::new(),
    }
}

/// The projects `name` is the package of; empty when it is not known. `addresses` are
/// those of its sources, then of its next version, then of its site: the first that is
/// in a repository gives it.
pub fn projects(name: &str, addresses: &[&str]) -> Vec<Project> {
    let mut found: Vec<Project> = Vec::new();
    let mut add = |project: Project| {
        if !found.contains(&project) {
            found.push(project);
        }
    };
    // `python@3.12` is Python.
    let name = name.split('@').next().unwrap_or(name);
    if !APART.contains(&name)
        && !addresses.iter().any(|address| is_part(address))
        && let Some(project) = addresses.iter().find_map(|address| repository(address))
    {
        add(project);
    }
    addresses
        .iter()
        .flat_map(|address| by_host(address))
        .for_each(&mut add);
    if let Ok(at) = TABLE.binary_search_by(|(known, _)| known.cmp(&name)) {
        TABLE[at]
            .1
            .split(' ')
            .map(Project::of_table)
            .for_each(&mut add);
    }
    found
}

/// Packages whose sources are not downloaded from their repository, or that are also
/// known elsewhere: their name (without `@version`), and where OSV has entries about
/// them. Sorted by name. Each was looked at: the project is the same one, its versions
/// are numbered the same way, and OSV has entries there.
///
/// Left out on purpose, because their entries would mislead: `openjdk` (versions
/// written in several ways, `8u402` and `1.8.0`), `mysql` of Bitnami (it is MariaDB),
/// `sqlite` and `nginx` of Bitnami (entries that never end, or about other programs).
/// The crates are those whose own page on crates.io names the same repository.
#[rustfmt::skip]
const TABLE: &[(&str, &str)] = &[
    ("alsa-lib", "github.com/alsa-project/alsa-lib"),
    ("aom", "aomedia.googlesource.com/aom"),
    ("arti", "crates.io:arti"),
    ("aspell", "github.com/gnuaspell/aspell"),
    ("avro-c", "github.com/apache/avro"),
    ("avro-cpp", "github.com/apache/avro"),
    ("avro-tools", "github.com/apache/avro"),
    ("bash", "http.git.savannah.gnu.org/git/bash"),
    ("bat", "crates.io:bat"),
    ("bento4", "github.com/axiomatic-systems/bento4"),
    ("bingrep", "crates.io:bingrep"),
    ("binutils", "sourceware.org/git/binutils-gdb"),
    ("bluez", "github.com/bluez/bluez"),
    ("buffa", "crates.io:buffa"),
    ("cargo-component", "crates.io:cargo-component"),
    ("cargo-nextest", "crates.io:cargo-nextest"),
    ("cfitsio", "github.com/heasarc/cfitsio"),
    ("composer", "github.com/composer/composer"),
    ("comrak", "crates.io:comrak"),
    ("coreutils", "github.com/coreutils/coreutils cgit.git.savannah.gnu.org/cgit/coreutils"),
    ("dav1d", "code.videolan.org/videolan/dav1d"),
    ("deno", "crates.io:deno"),
    ("dnsmasq", "thekelleys.org.uk/dnsmasq"),
    ("dpkg", "git.dpkg.org/cgit/dpkg/dpkg"),
    ("e2fsprogs", "github.com/tytso/e2fsprogs"),
    ("elfutils", "sourceware.org/git/elfutils"),
    ("evtx", "crates.io:evtx"),
    ("exiftool", "github.com/exiftool/exiftool"),
    ("exim", "github.com/exim/exim"),
    ("eza", "crates.io:eza"),
    ("faac", "github.com/knik0/faac"),
    ("faad2", "github.com/knik0/faad2"),
    ("fallow", "crates.io:fallow"),
    ("fetchmail", "gitlab.com/fetchmail/fetchmail"),
    ("flac", "github.com/xiph/flac"),
    ("freetype", "gitlab.freedesktop.org/freetype/freetype github.com/freetype/freetype"),
    ("fuseki", "github.com/apache/jena"),
    ("gawk", "cgit.git.savannah.gnu.org/cgit/gawk"),
    ("gcc", "github.com/gcc-mirror/gcc"),
    ("gdb", "sourceware.org/git/binutils-gdb"),
    ("git", "github.com/git/git Bitnami:git"),
    ("git-delta", "crates.io:git-delta"),
    ("gitoxide", "crates.io:gitoxide"),
    ("glibc", "sourceware.org/git/glibc github.com/bminor/glibc"),
    ("gnupg", "github.com/gpg/gnupg git.gnupg.org/gnupg"),
    ("gnutls", "gitlab.com/gnutls/gnutls github.com/gnutls/gnutls"),
    ("go", "github.com/golang/go Go:stdlib Go:toolchain"),
    ("gradle", "github.com/gradle/gradle"),
    ("grin", "crates.io:grin"),
    ("haproxy", "github.com/haproxy/haproxy Bitnami:haproxy"),
    ("hurl", "crates.io:hurl"),
    ("iperf3", "github.com/esnet/iperf"),
    ("jxl-oxide", "crates.io:jxl-oxide"),
    ("kafka", "github.com/apache/kafka"),
    ("krb5", "github.com/krb5/krb5"),
    ("ldns", "github.com/nlnetlabs/ldns"),
    ("libarchive", "github.com/libarchive/libarchive"),
    ("libgcrypt", "github.com/gpg/libgcrypt git.gnupg.org/libgcrypt"),
    ("libidn", "cgit.git.savannah.gnu.org/cgit/libidn"),
    ("libksba", "github.com/gpg/libksba"),
    ("libpng", "github.com/pnggroup/libpng"),
    ("libpq", "github.com/postgres/postgres Bitnami:postgresql"),
    ("librsvg", "crates.io:librsvg"),
    ("libssh", "git.libssh.org/projects/libssh"),
    ("libtasn1", "gitlab.com/gnutls/libtasn1"),
    ("libtiff", "gitlab.com/libtiff/libtiff"),
    ("libvorbis", "gitlab.xiph.org/xiph/vorbis github.com/xiph/vorbis"),
    ("libzip", "github.com/nih-at/libzip"),
    ("little-cms2", "github.com/mm2/little-cms"),
    ("lldpd", "github.com/lldpd/lldpd"),
    ("lol-html", "crates.io:lol-html"),
    ("lua", "github.com/lua/lua Bitnami:lua"),
    ("mariadb", "github.com/mariadb/server Bitnami:mariadb"),
    ("mariadb-connector-c", "github.com/mariadb-corporation/mariadb-connector-c"),
    ("mdbook", "crates.io:mdbook"),
    ("miniserve", "crates.io:miniserve"),
    ("mise", "crates.io:mise"),
    ("mosquitto", "github.com/eclipse-mosquitto/mosquitto github.com/eclipse/mosquitto"),
    ("mujs", "github.com/ccxvii/mujs"),
    ("mysql", "github.com/mysql/mysql-server"),
    ("mysql-client", "github.com/mysql/mysql-server"),
    ("ncurses", "github.com/mirror/ncurses"),
    ("nginx", "github.com/nginx/nginx"),
    ("nifi-toolkit", "github.com/apache/nifi"),
    ("nmap", "github.com/nmap/nmap"),
    ("node", "github.com/nodejs/node Bitnami:node"),
    ("nsd", "github.com/nlnetlabs/nsd"),
    ("openldap", "github.com/openldap/openldap git.openldap.org/openldap/openldap Bitnami:openldap"),
    ("openvpn", "github.com/openvpn/openvpn"),
    ("ouch", "crates.io:ouch"),
    ("perl", "github.com/perl/perl5"),
    ("php", "github.com/php/php-src Bitnami:php"),
    ("phpmyadmin", "github.com/phpmyadmin/phpmyadmin"),
    ("pixman", "gitlab.freedesktop.org/pixman/pixman"),
    ("postgresql", "github.com/postgres/postgres Bitnami:postgresql"),
    ("python", "github.com/python/cpython Bitnami:python"),
    ("qtbase", "github.com/qt/qtbase code.qt.io/qt/qtbase"),
    ("qtsvg", "github.com/qt/qtsvg code.qt.io/qt/qtsvg"),
    ("quickjs", "github.com/bellard/quickjs"),
    ("rage", "crates.io:rage"),
    ("redis", "github.com/redis/redis Bitnami:redis"),
    ("ripgrep", "crates.io:ripgrep"),
    ("rojo", "crates.io:rojo"),
    ("rsync", "github.com/rsyncproject/rsync git.samba.org/rsync"),
    ("rsyslog", "github.com/rsyslog/rsyslog"),
    ("ruby", "github.com/ruby/ruby Bitnami:ruby"),
    ("rustls-ffi", "crates.io:rustls-ffi"),
    ("samba", "github.com/samba-team/samba gitlab.com/samba-team/samba"),
    ("sccache", "crates.io:sccache"),
    ("sd", "crates.io:sd"),
    ("solr", "github.com/apache/solr"),
    ("speex", "github.com/xiph/speex"),
    ("spytrap-adb", "crates.io:spytrap-adb"),
    ("sqlite", "github.com/sqlite/sqlite"),
    ("sqlpage", "crates.io:sqlpage"),
    ("starship", "crates.io:starship"),
    ("static-web-server", "crates.io:static-web-server"),
    ("subversion", "Bitnami:subversion"),
    ("suricata", "github.com/oisf/suricata"),
    ("tika", "github.com/apache/tika"),
    ("tomcat", "github.com/apache/tomcat Bitnami:tomcat"),
    ("topgrade", "crates.io:topgrade"),
    ("tor", "gitlab.torproject.org/tpo/core/tor github.com/torproject/tor"),
    ("uv", "crates.io:uv"),
    ("valkey", "github.com/valkey-io/valkey Bitnami:valkey"),
    ("w3m", "github.com/tats/w3m"),
    ("wasmer", "crates.io:wasmer"),
    ("wasmtime", "crates.io:wasmtime"),
    ("webp", "chromium.googlesource.com/webm/libwebp github.com/webmproject/libwebp"),
    ("wget", "cgit.git.savannah.gnu.org/cgit/wget gitlab.com/gnuwget/wget git.savannah.gnu.org/git/wget http.git.savannah.gnu.org/git/wget"),
    ("yara-x", "crates.io:yara-x"),
    ("zeptoclaw", "crates.io:zeptoclaw"),
    ("zlib-rs", "crates.io:zlib-rs"),
    ("znc", "github.com/znc/znc"),
    ("zsh", "github.com/zsh-users/zsh"),
];

/// Packages of a part of a repository whose entries are about the other parts, or that
/// are not numbered as the entries are (`lrzip` 0.7.4 comes after 0.651): the
/// comparison would be wrong, so the repository is not used.
const APART: &[&str] = &[
    "appium",
    "dbx-cli",
    "ente-cli",
    "gitoxide",
    "linkerd",
    "lrzip",
    "macvim",
    "msgpack",
    "rattler-index",
    "rure",
];

/// Entries about two repositories are sometimes found by asking for one alone. For
/// these, the other must be asked for too; only what is about the first is then kept.
#[rustfmt::skip]
const THROUGH: &[(&str, &str)] = &[
    ("github.com/ffmpeg/ffmpeg", "git.ffmpeg.org/ffmpeg code.ffmpeg.org/FFmpeg/FFmpeg"),
    ("github.com/git/git", "github.com/git-for-windows/git"),
    ("github.com/imagemagick/imagemagick", "github.com/dlemstra/magick.net"),
    ("github.com/openssl/openssl", "github.com/kzalewski/openssl-1.1.1 github.com/nodejs/node"),
    ("github.com/perl/perl5", "github.com/jkeenan/file-path"),
    ("github.com/rsyncproject/rsync", "git.samba.org/rsync"),
    ("github.com/vim/vim", "github.com/neovim/neovim"),
    ("gitlab.com/gnutls/gnutls", "github.com/gnutls/gnutls"),
    ("gitlab.com/libtiff/libtiff", "gitlab.com/freedesktop-sdk/mirrors/gitlab/libtiff/libtiff github.com/libsdl-org/libtiff"),
    ("gitlab.com/qemu-project/qemu", "github.com/qemu/qemu"),
    ("gitlab.com/wireshark/wireshark", "github.com/wireshark/wireshark"),
    ("gitlab.freedesktop.org/gstreamer/gstreamer", "github.com/gstreamer/gstreamer"),
    ("gitlab.gnome.org/gnome/libxml2", "github.com/gnome/libxml2"),
    ("gitlab.gnome.org/gnome/libxslt", "github.com/gnome/libxml2"),
    ("sourceware.org/git/glibc", "github.com/bminor/glibc"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(name: &str, addresses: &[&str]) -> Vec<String> {
        projects(name, addresses)
            .iter()
            .map(Project::shown)
            .collect()
    }

    #[test]
    fn the_table_is_sorted_and_readable() {
        assert!(TABLE.windows(2).all(|two| two[0].0 < two[1].0));
        for (name, places) in TABLE.iter().chain(THROUGH) {
            assert!(!name.contains('@'), "{name}");
            for place in places.split(' ') {
                assert!(!place.is_empty() && !place.contains("//"), "{name}");
            }
        }
    }

    #[test]
    fn the_repository_is_read_in_an_address() {
        for (address, expected) in [
            (
                "https://github.com/BurntSushi/ripgrep/archive/refs/tags/15.1.0.tar.gz",
                "github.com/burntsushi/ripgrep",
            ),
            ("https://github.com/curl/curl.git", "github.com/curl/curl"),
            (
                "https://web.archive.org/web/20200101id_/https://github.com/a/b/x.zip",
                "github.com/a/b",
            ),
            (
                "https://gitlab.com/group/sub/tool/-/archive/v1/tool-v1.tar.gz",
                "gitlab.com/group/sub/tool",
            ),
        ] {
            assert_eq!(shown("made-up", &[address]), [expected], "{address}");
        }
        for address in [
            "https://github.com/curl",
            "https://example.com/a/b",
            "ftp://github.com/a/b",
            "https://gitlab.com/api/v4/projects/1/a",
            "",
        ] {
            assert!(shown("made-up", &[address]).is_empty(), "{address}");
        }
        // The sources first, the site last.
        assert_eq!(
            shown(
                "made-up",
                &[
                    "https://example.com/x.tgz",
                    "https://github.com/a/b",
                    "https://github.com/c/d"
                ]
            ),
            ["github.com/a/b"]
        );
    }

    #[test]
    fn the_place_of_the_sources_tells_the_project() {
        for (address, expected) in [
            (
                "https://files.pythonhosted.org/packages/ce/a4/9cc3/Typing_Extensions-4.1.0.tar.gz",
                "PyPI typing-extensions",
            ),
            ("https://registry.npmjs.org/npm/-/npm-11.0.0.tgz", "npm npm"),
            (
                "https://registry.npmjs.org/@angular/cli/-/cli-21.0.0.tgz",
                "npm @angular/cli",
            ),
            (
                "https://static.crates.io/crates/rhai/rhai-1.27.0.crate",
                "crates.io rhai",
            ),
            (
                "https://www.x.org/archive/individual/lib/libX11-1.8.12.tar.xz",
                "gitlab.freedesktop.org/xorg/lib/libx11",
            ),
            (
                "https://www.apache.org/dyn/closer.lua?path=httpd/httpd-2.4.66.tar.bz2",
                "github.com/apache/httpd",
            ),
        ] {
            assert_eq!(shown("made-up", &[address]), [expected], "{address}");
        }
        // Another project of the same directory, a part of a repository.
        for address in [
            "https://www.apache.org/dyn/closer.lua?path=tomcat/tomcat-connectors/native/2.0.17/source/tomcat-native-2.0.17-src.tar.gz",
            "https://github.com/grpc/grpc-go/archive/refs/tags/cmd/protoc-gen-go-grpc/v1.6.2.tar.gz",
        ] {
            let site = "https://github.com/grpc/grpc-go";
            assert_eq!(
                shown("made-up", &[address, site]).len(),
                usize::from(address.contains("apache"))
            );
            assert!(shown("made-up", &[address]).is_empty(), "{address}");
        }
        assert!(shown("lrzip", &["https://github.com/ckolivas/lrzip"]).is_empty());
    }

    #[test]
    fn a_versioned_package_is_the_same_project() {
        let python = shown("python@3.12", &["https://www.python.org/ftp/x.tgz"]);
        assert_eq!(python, ["github.com/python/cpython", "Bitnami python"]);
        assert_eq!(python, shown("python", &[]));
        assert!(shown("openjdk", &[]).is_empty());
    }

    #[test]
    fn a_project_is_asked_for_under_each_of_its_names() {
        let asked = |project: &Project| -> Vec<String> {
            project.asked().into_iter().map(|p| p.name).collect()
        };
        let gnome = Project::repository("gitlab.gnome.org/GNOME/libxslt");
        assert_eq!(
            asked(&gnome),
            [
                "https://gitlab.gnome.org/GNOME/libxslt",
                "https://gitlab.gnome.org/gnome/libxslt",
                "https://github.com/gnome/libxml2"
            ]
        );
        let crates = Project::new("crates.io", "ripgrep");
        assert_eq!(asked(&crates), ["ripgrep"]);
    }
}
