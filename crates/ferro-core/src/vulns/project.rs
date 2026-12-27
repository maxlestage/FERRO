//! Which project a package is the package of, for a database of vulnerabilities: the
//! repository of its sources, or its name in the registry of its language. Getting it
//! wrong would show the vulnerabilities of somebody else, so nothing is guessed from
//! a name alone: it is an address the catalog gives, a rule about the place the sources
//! are downloaded from, or the table below, checked one by one.

use std::collections::BTreeSet;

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
    pub fn new(ecosystem: &str, name: &str) -> Project {
        Project {
            ecosystem: ecosystem.to_owned(),
            name: name.to_owned(),
        }
    }

    pub fn repository(place: &str) -> Project {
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
            format!("{} {}", self.ecosystem, self.path())
        }
    }

    /// Its name, and the first number of the versions it has: a module of Go has that
    /// number at the end of its name from the second on (`github.com/caddyserver/caddy/v2`).
    fn split(&self) -> (&str, Option<&str>) {
        if self.ecosystem != "Go" || !self.name.contains('/') {
            return (&self.name, None);
        }
        match self.name.rsplit_once("/v") {
            Some((name, line)) if line.parse::<u32>().is_ok() => (name, Some(line)),
            _ => (&self.name, Some("1")),
        }
    }

    /// Its name without the number of a line of versions.
    pub fn path(&self) -> &str {
        self.split().0
    }

    /// The first number of its versions, when its name gives it. A module of Go without
    /// one has 0 and 1.
    pub fn line(&self) -> Option<&str> {
        self.split().1
    }

    /// The last part of its name: what its tags may start with (`curl-8_10_0`).
    pub fn short(&self) -> &str {
        self.path().rsplit('/').next().unwrap_or(&self.name)
    }

    /// The names it must be asked under. OSV tells `GNOME` from `gnome`, and has entries
    /// under both; and an entry about two repositories may be found by one alone.
    pub fn asked(&self) -> Vec<Project> {
        let mut names = vec![self.clone()];
        if self.ecosystem == GIT {
            let place = place(&self.name);
            names.extend(mirrors(&place).iter().map(|name| Project::repository(name)));
            if let Some((_, through)) = THROUGH.iter().find(|(name, _)| *name == place) {
                names.extend(through.split(' ').map(Project::repository));
            }
            for at in 0..names.len() {
                names.push(Project::new(GIT, &names[at].name.to_lowercase()));
            }
            let mut seen = BTreeSet::new();
            names.retain(|name| seen.insert(name.clone()));
        }
        names
    }

    /// The addresses of its repository and of its copies, as [`place`] writes them.
    pub fn places(&self) -> Vec<String> {
        let mut places = vec![place(&self.name)];
        let mirrors = mirrors(&places[0]);
        places.extend(mirrors.iter().map(|name| place(name)));
        places
    }

    /// Whether what is said of the repository at `place`, one of [`places`], is said of
    /// this line of versions.
    ///
    /// [`places`]: Project::places
    pub fn is_line_of(&self, at: &str) -> bool {
        let own = place(&self.name);
        own == at || !OLDER_LINES.contains(&own.as_str())
    }

    /// Whether `other` is a name of this project, not of another it is asked through.
    pub fn is_same(&self, other: &Project) -> bool {
        self.ecosystem == other.ecosystem
            && (self.ecosystem != GIT || self.places().contains(&place(&other.name)))
    }

    /// Whether a package of an entry is this one. The registries of Rust and of Python
    /// do not tell `mdBook` from `mdbook`, nor `a_b` from `a-b`.
    pub fn is(&self, ecosystem: &str, name: &str) -> bool {
        // `Debian:12`: an ecosystem may have a version.
        self.ecosystem == ecosystem
            && match ecosystem {
                "crates.io" | "PyPI" => same_name(&self.name) == same_name(name),
                _ => self.name == name,
            }
    }
}

fn same_name(name: &str) -> String {
    name.to_lowercase().replace(['_', '.'], "-")
}

/// The other addresses of a repository, given as [`place`] writes it: the same sources,
/// with the same versions.
fn mirrors(place: &str) -> Vec<String> {
    let mut found: Vec<String> = MIRRORS
        .iter()
        .filter(|group| group.iter().any(|name| name.to_lowercase() == place))
        .flat_map(|group| group.iter().map(|name| (*name).to_owned()))
        .collect();
    // GNOME keeps a copy of each of its repositories on GitHub.
    if let Some(name) = place.strip_prefix("gitlab.gnome.org/gnome/") {
        found.push(format!("github.com/gnome/{name}"));
    }
    if let Some(name) = place.strip_prefix("github.com/gnome/") {
        found.push(format!("gitlab.gnome.org/GNOME/{name}"));
    }
    found.retain(|name| name.to_lowercase() != place);
    found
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
    let name = spelled(address)?;
    // GitHub does not tell capitals apart, OSV does: it has them all in small letters.
    Some(Project::repository(&if name.starts_with("github.com/") {
        name.to_lowercase()
    } else {
        name
    }))
}

/// See [`repository`]: with the capitals of the address.
fn spelled(address: &str) -> Option<String> {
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
    Some(format!("{host}/{repository}"))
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

/// The highest number a module of Go is asked under. All are, so that the question does
/// not tell which version is installed; none of the packages of Homebrew has more.
const GO_LINES: u32 = 12;

/// The modules of Go whose name is not the address of their repository, or that had
/// another one.
#[rustfmt::skip]
const MODULES: &[(&str, &str)] = &[
    ("github.com/chainguard-dev/apko", "chainguard.dev/apko"),
    ("github.com/chainguard-dev/melange", "chainguard.dev/melange"),
    ("github.com/dagucloud/dagu", "github.com/dagu-org/dagu"),
    ("github.com/devspace-sh/devspace", "github.com/loft-sh/devspace"),
    ("github.com/etcd-io/etcd", "go.etcd.io/etcd"),
    ("github.com/filosottile/age", "filippo.io/age"),
    ("github.com/go-gitea/gitea", "code.gitea.io/gitea"),
    ("github.com/goshs-labs/goshs", "goshs.de/goshs"),
    ("github.com/helm/helm", "helm.sh/helm"),
    ("github.com/istio/istio", "istio.io/istio"),
    ("github.com/kubernetes/kops", "k8s.io/kops"),
    ("github.com/kubernetes/kubernetes", "k8s.io/kubernetes"),
    ("github.com/kubernetes/minikube", "k8s.io/minikube"),
    ("github.com/kubevela/kubevela", "github.com/oam-dev/kubevela"),
    ("github.com/kubevirt/kubevirt", "kubevirt.io/kubevirt"),
    ("github.com/meshery/meshery", "github.com/layer5io/meshery"),
    ("github.com/miniflux/v2", "miniflux.app"),
    ("github.com/moby/moby", "github.com/docker/docker"),
    ("github.com/oras-project/oras", "oras.land/oras"),
    ("github.com/podman-container-tools/podman", "github.com/containers/podman"),
    ("github.com/protocolbuffers/protobuf-go", "google.golang.org/protobuf"),
    ("github.com/velero-io/velero", "github.com/vmware-tanzu/velero"),
    ("github.com/vitessio/vitess", "vitess.io/vitess"),
    ("github.com/volcano-sh/volcano", "volcano.sh/volcano"),
    ("github.com/woodpecker-ci/woodpecker", "go.woodpecker-ci.org/woodpecker"),
];

/// The modules of Go the repository of `addresses` may be: Go names them by their
/// address, so nothing is guessed. One that does not exist has no entry.
pub fn modules(name: &str, addresses: &[&str]) -> Vec<Project> {
    let mut names: Vec<String> = Vec::new();
    let name = name.split('@').next().unwrap_or(name);
    if APART.contains(&name)
        || PUBLISHED_APART.iter().any(|(known, _)| *known == name)
        || addresses.iter().any(|address| is_part(address))
    {
        return Vec::new();
    }
    let written = addresses.iter().find_map(|address| spelled(address));
    if let Some(written) = written.filter(|name| name.starts_with("github.com/")) {
        let small = written.to_lowercase();
        let others = MODULES
            .iter()
            .filter(|(repository, _)| *repository == small);
        names.extend(others.map(|(_, module)| (*module).to_owned()));
        names.extend([written, small]);
        names.dedup();
    }
    let mut found = Vec::new();
    for name in names {
        found.push(Project::new("Go", &name));
        found.extend((2..=GO_LINES).map(|line| Project::new("Go", &format!("{name}/v{line}"))));
    }
    found
}

/// The projects `name` is the package of; empty when it is not known. `addresses` are
/// those of its sources, then of its next version, then of its site: the first that is
/// in a repository gives it.
pub fn projects(name: &str, addresses: &[&str]) -> Vec<Project> {
    let mut found: Vec<Project> = Vec::new();
    let mut add = |project: Project| {
        let copy = project.ecosystem == GIT
            && found.iter().any(|other| {
                other.ecosystem == GIT && other.places().contains(&place(&project.name))
            });
        if !copy && !found.contains(&project) {
            found.push(project);
        }
    };
    // `python@3.12` is Python, and so is `python3.12`.
    let name = match name.split('@').next().unwrap_or(name) {
        line if line.starts_with("python3.") => "python",
        name => name,
    };
    // The project publishes its binaries in a repository of their own.
    let addresses: Vec<&str> = match PUBLISHED_APART.iter().find(|(known, _)| *known == name) {
        Some((_, apart)) => {
            let others = addresses.iter().copied();
            others.filter(|a| !place(a).contains(apart)).collect()
        }
        None => addresses.to_vec(),
    };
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
/// `sqlite` of Bitnami (it leaves out since when), `keydb` of Bitnami (the numbers are
/// those of Redis).
/// The crates are those whose own page on crates.io names the same repository. The names
/// in the other registries come from the advisories that link to the repository.
#[rustfmt::skip]
const TABLE: &[(&str, &str)] = &[
    ("activemq", "Bitnami:activemq"),
    ("alsa-lib", "github.com/alsa-project/alsa-lib"),
    ("aom", "aomedia.googlesource.com/aom"),
    ("apache-spark", "PyPI:pyspark Bitnami:spark"),
    ("appwrite", "npm:appwrite-cli"),
    ("apr", "Bitnami:apr"),
    ("apr-util", "Bitnami:apr-util"),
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
    ("boa", "crates.io:boa_engine"),
    ("brotli", "PyPI:brotli Bitnami:brotli"),
    ("buffa", "crates.io:buffa"),
    ("bun", "npm:bun"),
    ("cargo-component", "crates.io:cargo-component"),
    ("cargo-nextest", "crates.io:cargo-nextest"),
    ("cassandra", "Bitnami:cassandra"),
    ("cfitsio", "github.com/heasarc/cfitsio"),
    ("checkov", "Bitnami:checkov"),
    ("cloudflare-quiche", "crates.io:quiche"),
    ("composer", "github.com/composer/composer Bitnami:composer"),
    ("comrak", "crates.io:comrak"),
    ("coreutils", "github.com/coreutils/coreutils cgit.git.savannah.gnu.org/cgit/coreutils"),
    ("cosign", "Bitnami:cosign"),
    ("couchdb", "Bitnami:couchdb"),
    ("crossplane", "Bitnami:crossplane"),
    ("dav1d", "code.videolan.org/videolan/dav1d"),
    ("deno", "crates.io:deno"),
    ("dnsmasq", "thekelleys.org.uk/dnsmasq"),
    ("dpkg", "git.dpkg.org/cgit/dpkg/dpkg"),
    ("duckdb", "PyPI:duckdb"),
    ("e2fsprogs", "github.com/tytso/e2fsprogs"),
    ("elfutils", "sourceware.org/git/elfutils"),
    ("envd", "PyPI:envd"),
    ("envoy", "Bitnami:envoy"),
    ("esbuild", "npm:esbuild"),
    ("etcd", "Bitnami:etcd"),
    ("evtx", "crates.io:evtx"),
    ("exiftool", "github.com/exiftool/exiftool"),
    ("exim", "github.com/exim/exim"),
    ("eza", "crates.io:eza"),
    ("faac", "github.com/knik0/faac"),
    ("faad2", "github.com/knik0/faad2"),
    ("fallow", "crates.io:fallow npm:fallow"),
    ("fetchmail", "gitlab.com/fetchmail/fetchmail"),
    ("flac", "github.com/xiph/flac"),
    ("flawfinder", "PyPI:flawfinder"),
    ("fluent-bit", "Bitnami:fluent-bit"),
    ("freetype", "gitlab.freedesktop.org/freetype/freetype github.com/freetype/freetype"),
    ("fuseki", "github.com/apache/jena"),
    ("gawk", "cgit.git.savannah.gnu.org/cgit/gawk"),
    ("gcc", "github.com/gcc-mirror/gcc"),
    ("gdal", "PyPI:gdal Bitnami:gdal"),
    ("git", "github.com/git/git Bitnami:git"),
    ("git-delta", "crates.io:git-delta"),
    ("git-lfs", "Bitnami:git-lfs"),
    ("gitea", "Bitnami:gitea"),
    ("gitlab-runner", "Bitnami:gitlab-runner"),
    ("gitoxide", "crates.io:gitoxide"),
    ("glibc", "sourceware.org/git/glibc github.com/bminor/glibc"),
    ("gnupg", "github.com/gpg/gnupg git.gnupg.org/gnupg"),
    ("gnutls", "gitlab.com/gnutls/gnutls github.com/gnutls/gnutls"),
    ("go", "github.com/golang/go Go:stdlib Go:toolchain Bitnami:golang"),
    ("gradle", "github.com/gradle/gradle Bitnami:gradle"),
    ("grafana", "Bitnami:grafana"),
    ("grafana-alloy", "Bitnami:grafana-alloy"),
    ("grin", "crates.io:grin"),
    ("grpc", "PyPI:grpcio"),
    ("hadoop", "Bitnami:hadoop"),
    ("haproxy", "github.com/haproxy/haproxy Bitnami:haproxy"),
    ("helm", "Bitnami:helm"),
    ("hermes-agent", "PyPI:hermes-agent"),
    ("httpd", "Bitnami:apache"),
    ("httpie", "PyPI:httpie"),
    ("hurl", "crates.io:hurl"),
    ("iperf3", "github.com/esnet/iperf"),
    ("jenkins", "Bitnami:jenkins"),
    ("jj", "crates.io:jj-cli"),
    ("json-c", "Bitnami:json-c"),
    ("json5", "npm:json5"),
    ("jupyterlab", "Bitnami:jupyterlab"),
    ("jxl-oxide", "crates.io:jxl-oxide"),
    ("kafka", "github.com/apache/kafka Bitnami:kafka"),
    ("krb5", "github.com/krb5/krb5"),
    ("kustomize", "Bitnami:kustomize"),
    ("kyverno", "Bitnami:kyverno"),
    ("ldns", "github.com/nlnetlabs/ldns"),
    ("libarchive", "github.com/libarchive/libarchive"),
    ("libgcrypt", "github.com/gpg/libgcrypt git.gnupg.org/libgcrypt"),
    ("libidn", "cgit.git.savannah.gnu.org/cgit/libidn"),
    ("libksba", "github.com/gpg/libksba"),
    ("libmaxminddb", "Bitnami:libmaxminddb"),
    ("libmemcached", "Bitnami:libmemcached"),
    ("libpng", "github.com/pnggroup/libpng"),
    ("libpq", "github.com/postgres/postgres Bitnami:postgresql"),
    ("librsvg", "crates.io:librsvg"),
    ("libssh", "git.libssh.org/projects/libssh"),
    ("libtasn1", "gitlab.com/gnutls/libtasn1"),
    ("libtensorflow", "PyPI:tensorflow Bitnami:tensorflow"),
    ("libtiff", "gitlab.com/libtiff/libtiff"),
    ("libvorbis", "gitlab.xiph.org/xiph/vorbis github.com/xiph/vorbis"),
    ("libzip", "github.com/nih-at/libzip"),
    ("lief", "PyPI:lief"),
    ("lightgbm", "PyPI:lightgbm"),
    ("little-cms2", "github.com/mm2/little-cms"),
    ("lldpd", "github.com/lldpd/lldpd"),
    ("logstash", "Bitnami:logstash"),
    ("lol-html", "crates.io:lol-html"),
    ("lua", "github.com/lua/lua Bitnami:lua"),
    ("mariadb", "github.com/mariadb/server Bitnami:mariadb"),
    ("mariadb-connector-c", "github.com/mariadb-corporation/mariadb-connector-c"),
    ("maven", "Bitnami:maven"),
    ("mcp-server-kubernetes", "npm:mcp-server-kubernetes"),
    ("mdbook", "crates.io:mdbook"),
    ("memcached", "Bitnami:memcached"),
    ("miniserve", "crates.io:miniserve"),
    ("mise", "crates.io:mise"),
    ("mlx", "PyPI:mlx"),
    ("modsecurity", "Bitnami:modsecurity"),
    ("mosquitto", "github.com/eclipse-mosquitto/mosquitto github.com/eclipse/mosquitto"),
    ("mujs", "github.com/ccxvii/mujs"),
    ("mysql", "github.com/mysql/mysql-server"),
    ("mysql-client", "github.com/mysql/mysql-server"),
    ("nanopb", "PyPI:nanopb"),
    ("nats-server", "Bitnami:nats"),
    ("ncurses", "github.com/mirror/ncurses"),
    ("neo4j", "Bitnami:neo4j"),
    ("nginx", "github.com/nginx/nginx Bitnami:nginx"),
    ("nifi", "Bitnami:nifi"),
    ("nifi-toolkit", "github.com/apache/nifi"),
    ("nmap", "github.com/nmap/nmap"),
    ("node", "github.com/nodejs/node Bitnami:node"),
    ("nono", "crates.io:nono-cli"),
    ("nsd", "github.com/nlnetlabs/nsd"),
    ("onnx", "PyPI:onnx"),
    ("open-babel", "PyPI:openbabel"),
    ("openbao", "Bitnami:openbao"),
    ("openblas", "Bitnami:openblas"),
    ("opencode", "npm:opencode-ai"),
    ("opencolorio", "PyPI:opencolorio"),
    ("openexr", "PyPI:openexr"),
    ("openldap", "github.com/openldap/openldap git.openldap.org/openldap/openldap Bitnami:openldap"),
    ("openvpn", "github.com/openvpn/openvpn"),
    ("oras", "Bitnami:oras"),
    ("ouch", "crates.io:ouch"),
    ("percona-xtrabackup", "Bitnami:percona-xtrabackup"),
    ("perl", "github.com/perl/perl5"),
    ("pgbouncer", "Bitnami:pgbouncer"),
    ("php", "github.com/php/php-src Bitnami:php"),
    ("phpmyadmin", "github.com/phpmyadmin/phpmyadmin Bitnami:phpmyadmin"),
    ("pillow", "Bitnami:pillow"),
    ("pixman", "gitlab.freedesktop.org/pixman/pixman"),
    ("pnpm", "npm:pnpm"),
    ("postgis", "Bitnami:postgis"),
    ("postgresql", "github.com/postgres/postgres Bitnami:postgresql"),
    ("powershell", "Bitnami:powershell"),
    ("prometheus", "Bitnami:prometheus"),
    ("protobuf", "Bitnami:protobuf"),
    ("python", "github.com/python/cpython Bitnami:python"),
    ("pytorch", "PyPI:torch Bitnami:pytorch"),
    ("qtbase", "github.com/qt/qtbase code.qt.io/qt/qtbase"),
    ("qtsvg", "github.com/qt/qtsvg code.qt.io/qt/qtsvg"),
    ("quickjs", "github.com/bellard/quickjs"),
    ("rabbitmq", "Bitnami:rabbitmq"),
    ("rabbitmq-c", "Bitnami:rabbitmq-c"),
    ("rage", "crates.io:rage"),
    ("rclone", "Bitnami:rclone"),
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
    ("seaweedfs", "Bitnami:seaweedfs"),
    ("semver", "npm:semver"),
    ("sentencepiece", "PyPI:sentencepiece"),
    ("serverless", "npm:serverless"),
    ("sickchill", "PyPI:sickchill"),
    ("solr", "github.com/apache/solr Bitnami:solr"),
    ("speex", "github.com/xiph/speex"),
    ("spytrap-adb", "crates.io:spytrap-adb"),
    ("sqlite", "github.com/sqlite/sqlite"),
    ("sqlpage", "crates.io:sqlpage"),
    ("starship", "crates.io:starship"),
    ("static-web-server", "crates.io:static-web-server"),
    ("subversion", "Bitnami:subversion"),
    ("suricata", "github.com/oisf/suricata"),
    ("svgo", "npm:svgo"),
    ("syncthing", "Bitnami:syncthing"),
    ("tika", "github.com/apache/tika"),
    ("tmux", "github.com/tmux/tmux"),
    ("tomcat", "github.com/apache/tomcat Bitnami:tomcat"),
    ("topgrade", "crates.io:topgrade"),
    ("tor", "gitlab.torproject.org/tpo/core/tor github.com/torproject/tor"),
    ("ungit", "npm:ungit"),
    ("unicorn", "PyPI:unicorn"),
    ("unixodbc", "Bitnami:unixodbc"),
    ("uutils-coreutils", "crates.io:coreutils"),
    ("uv", "crates.io:uv PyPI:uv"),
    ("valkey", "github.com/valkey-io/valkey Bitnami:valkey"),
    ("varnish", "Bitnami:varnish"),
    ("vite-plus", "npm:vite-plus"),
    ("w3m", "github.com/tats/w3m"),
    ("wasmer", "crates.io:wasmer"),
    ("wasmtime", "crates.io:wasmtime"),
    ("webp", "chromium.googlesource.com/webm/libwebp github.com/webmproject/libwebp"),
    ("wget", "cgit.git.savannah.gnu.org/cgit/wget gitlab.com/gnuwget/wget git.savannah.gnu.org/git/wget http.git.savannah.gnu.org/git/wget"),
    ("workerd", "npm:workerd"),
    ("xgrammar", "PyPI:xgrammar"),
    ("xrootd", "PyPI:xrootd"),
    ("yara-x", "crates.io:yara-x"),
    ("yarn", "npm:yarn"),
    ("yt-dlp", "PyPI:yt-dlp"),
    ("zeptoclaw", "crates.io:zeptoclaw"),
    ("zizmor", "PyPI:zizmor"),
    ("zlib-rs", "crates.io:zlib-rs"),
    ("znc", "github.com/znc/znc"),
    ("zookeeper", "Bitnami:zookeeper"),
    ("zsh", "github.com/zsh-users/zsh"),
];

/// Packages of a part of a repository whose entries are about the other parts, or that
/// are not numbered as the entries are (`lrzip` 0.7.4 comes after 0.651; the entries of
/// the repository of `gdb` have the numbers of binutils): the comparison would be wrong,
/// so the repository is not used. `openjdk@8` is `1.8.0-402`
/// where entries say `8u402`.
const APART: &[&str] = &[
    "appium",
    "dbx-cli",
    "ente-cli",
    "gdb",
    "gitoxide",
    "linkerd",
    "lrzip",
    "macvim",
    "msgpack",
    "openjdk",
    "rattler-index",
    "rure",
];

/// Packages of the repository a project publishes its binaries in, about which no entry
/// is: the table has the one of its sources.
const PUBLISHED_APART: &[(&str, &str)] = &[
    ("python", "github.com/astral-sh/python-build-standalone"),
    ("tmux", "github.com/tmux/tmux-builds"),
];

/// The packages of FERRO's own registry written in Rust whose name on crates.io is not in
/// the table: it is not known, or the crate of that name is of somebody else (`rtk`).
/// The catalog of Homebrew says it of its own packages; a formula of FERRO does not.
#[rustfmt::skip]
const IN_RUST: &[&str] = &[
    "ast-grep", "atuin", "biome", "bottom", "delta", "difftastic", "dprint", "dua-cli", "dust",
    "fd", "fnm", "git-cliff", "gitui", "herdr", "hexyl", "hyperfine", "jaq", "just", "lsd",
    "nushell", "oha", "pastel", "procs", "rtk", "ruff", "rustup", "stylua", "tailspin", "tealdeer",
    "television", "tokei", "tree-sitter", "typos", "typst", "watchexec", "xh", "yazi", "zellij",
    "zola", "zoxide",
];

/// The registry of the language a package of FERRO's own registry is written in, when
/// the package may have entries there.
pub fn language(name: &str) -> Option<&'static str> {
    IN_RUST.contains(&name).then_some("crates.io")
}

/// The addresses of the same repository: copies, former names, a move. Entries are filed
/// under one or another. Each was looked at among those OSV has entries about.
#[rustfmt::skip]
const MIRRORS: &[&[&str]] = &[
    &["chromium.googlesource.com/webm/libvpx", "github.com/webmproject/libvpx"],
    &["chromium.googlesource.com/webm/libwebp", "github.com/webmproject/libwebp"],
    &["cgit.git.savannah.gnu.org/cgit/coreutils", "https.git.savannah.gnu.org/git/coreutils", "github.com/coreutils/coreutils"],
    &["cgit.git.savannah.gnu.org/cgit/emacs", "https.git.savannah.gnu.org/git/emacs", "github.com/emacs-mirror/emacs"],
    &["cgit.git.savannah.gnu.org/cgit/wget", "git.savannah.gnu.org/git/wget", "github.com/mirror/wget", "gitlab.com/gnuwget/wget", "http.git.savannah.gnu.org/git/wget", "https.git.savannah.gnu.org/git/wget"],
    &["code.ffmpeg.org/FFmpeg/FFmpeg", "git.ffmpeg.org/ffmpeg", "github.com/ffmpeg/ffmpeg"],
    &["code.qt.io/qt/qtbase", "github.com/qt/qtbase"],
    &["code.qt.io/qt/qtsvg", "github.com/qt/qtsvg"],
    &["gcc.gnu.org/cgit/gcc", "github.com/gcc-mirror/gcc"],
    &["git.code.sf.net/p/matio/matio", "github.com/tbeu/matio"],
    &["git.ghostscript.com/jbig2dec", "github.com/artifexsoftware/jbig2dec"],
    &["git.ghostscript.com/mupdf", "github.com/artifexsoftware/mupdf"],
    &["git.gnupg.org/gnupg", "github.com/gpg/gnupg"],
    &["git.gnupg.org/libgcrypt", "github.com/gpg/libgcrypt"],
    &["git.haproxy.org/git/haproxy", "github.com/haproxy/haproxy"],
    &["git.openldap.org/openldap/openldap", "github.com/openldap/openldap"],
    &["git.qemu.org/git/qemu", "github.com/qemu/qemu", "gitlab.com/qemu-project/qemu"],
    &["git.samba.org/rsync", "github.com/rsyncproject/rsync"],
    &["anongit.freedesktop.org/git/poppler/poppler", "gitlab.freedesktop.org/poppler/poppler"],
    &["bitbucket.org/mpyne/game-music-emu", "github.com/libgme/game-music-emu"],
    &["codeberg.org/oath-toolkit/oath-toolkit", "gitlab.com/oath-toolkit/oath-toolkit"],
    &["codeberg.org/soundtouch/soundtouch", "gitlab.com/soundtouch/soundtouch"],
    &["github.com/antirez/redis", "github.com/redis/redis"],
    &["github.com/apache/lucene-solr", "github.com/apache/solr"],
    &["github.com/apple/cups", "github.com/openprinting/cups"],
    &["github.com/aquynh/capstone", "github.com/capstone-engine/capstone"],
    &["github.com/artifexsoftware/mujs", "github.com/ccxvii/mujs"],
    &["github.com/bminor/glibc", "sourceware.org/git/glibc"],
    &["github.com/bytecodealliance/wasm-micro-runtime", "github.com/wasm-micro-runtime/wasm-micro-runtime"],
    &["github.com/containers/podman", "github.com/podman-container-tools/podman"],
    &["github.com/eclipse-mosquitto/mosquitto", "github.com/eclipse/mosquitto"],
    &["github.com/ethereum/solidity", "github.com/argotorg/solidity"],
    &["github.com/facebook/zstd", "github.com/meta/zstd"],
    &["github.com/freetype/freetype", "gitlab.freedesktop.org/freetype/freetype"],
    &["github.com/ggerganov/llama.cpp", "github.com/ggml-org/llama.cpp"],
    &["github.com/git/git", "gitlab.com/git-scm/git"],
    &["github.com/glennrp/libpng", "github.com/pnggroup/libpng"],
    &["github.com/gnutls/gnutls", "gitlab.com/gnutls/gnutls"],
    &["github.com/gstreamer/gstreamer", "gitlab.freedesktop.org/gstreamer/gstreamer"],
    &["github.com/imagemagick/imagemagick", "github.com/imagemagick/imagemagick6"],
    &["github.com/infrastructureservices/dnsmasq", "thekelleys.org.uk/dnsmasq"],
    &["github.com/karelzak/util-linux", "github.com/util-linux/util-linux"],
    &["github.com/kitware/cmake", "gitlab.kitware.com/cmake/cmake"],
    &["github.com/kzalewski/openssl-1.1.1", "github.com/openssl/openssl"],
    &["github.com/libidn/libidn2", "gitlab.com/libidn/libidn2"],
    &["github.com/libressl-portable/portable", "github.com/libressl/portable"],
    &["github.com/libsdl-org/libtiff", "github.com/vadz/libtiff", "gitlab.com/freedesktop-sdk/mirrors/gitlab/libtiff/libtiff", "gitlab.com/libtiff/libtiff"],
    &["github.com/libsixel/libsixel", "github.com/saitoha/libsixel"],
    &["github.com/libvirt/libvirt", "gitlab.com/libvirt/libvirt"],
    &["github.com/lilypond/lilypond", "gitlab.com/lilypond/lilypond"],
    &["github.com/mesa/mesa", "gitlab.freedesktop.org/mesa/mesa"],
    &["github.com/mirror/libx11", "gitlab.freedesktop.org/xorg/lib/libx11"],
    &["github.com/muttmua/mutt", "gitlab.com/muttmua/mutt"],
    &["github.com/ndevilla/iniparser", "gitlab.com/iniparser/iniparser"],
    &["github.com/polkit-org/polkit", "gitlab.freedesktop.org/polkit/polkit"],
    &["github.com/python-imaging/pillow", "github.com/python-pillow/pillow"],
    &["github.com/radare/radare2", "github.com/radareorg/radare2"],
    &["github.com/samba-team/samba", "gitlab.com/samba-team/samba"],
    &["github.com/systemd/systemd", "github.com/systemd/systemd-stable"],
    &["github.com/torproject/tor", "gitlab.com/torproject/tor", "gitlab.torproject.org/tpo/core/tor"],
    &["github.com/wireshark/wireshark", "gitlab.com/wireshark/wireshark"],
    &["github.com/xiph/vorbis", "gitlab.xiph.org/xiph/vorbis"],
];

/// Repositories of an older line, whose entries are often about the main one: "before
/// 7.0.8-8" may not be said of ImageMagick 6.
const OLDER_LINES: &[&str] = &["github.com/imagemagick/imagemagick6"];

/// The service files an entry about several repositories under one of them, the first by
/// its name, and does not give it to those who ask for another: Terrapin, of every
/// program with SSH, is found under `eugeny/russh`. For these projects, the others must
/// be asked for too; only what is about the first is then kept. Measured in December
/// 2026 on all the entries about repositories, for the packages of Homebrew.
#[rustfmt::skip]
const THROUGH: &[(&str, &str)] = &[
    ("github.com/ansible/ansible", "github.com/ansible-collections/amazon.aws"),
    ("github.com/apache/arrow", "github.com/andybalholm/brotli"),
    ("github.com/apache/solr", "github.com/akka/akka-http"),
    ("github.com/apache/spark", "github.com/apache/hive"),
    ("github.com/apache/tomcat", "github.com/akka/akka-http"),
    ("github.com/apache/trafficserver", "github.com/akka/akka-http"),
    ("github.com/aquasecurity/trivy", "github.com/aquasecurity/setup-trivy"),
    ("github.com/artifexsoftware/ghostpdl-downloads", "github.com/artifexsoftware/ghostpdl"),
    ("github.com/caddyserver/caddy", "github.com/akka/akka-http"),
    ("github.com/dart-lang/sdk", "github.com/dart-lang/pub"),
    ("github.com/django/django", "github.com/django/asgiref"),
    ("github.com/docker/compose", "github.com/docker/cli"),
    ("github.com/drakkan/sftpgo", "github.com/eugeny/russh"),
    ("github.com/duckdb/duckdb", "github.com/andybalholm/brotli"),
    ("github.com/envoyproxy/envoy", "github.com/akka/akka-http github.com/andybalholm/brotli"),
    ("github.com/erlang/otp", "github.com/eugeny/russh"),
    ("github.com/erlang/rebar3", "github.com/erlang/otp"),
    ("github.com/flux159/mcp-server-kubernetes", "github.com/cyanheads/git-mcp-server"),
    ("github.com/freeglut/freeglut", "github.com/artifexsoftware/mupdf"),
    ("github.com/git/git", "github.com/git-for-windows/git"),
    ("github.com/golang/go", "github.com/akka/akka-http"),
    ("github.com/google/brotli", "github.com/andybalholm/brotli github.com/bugsink/bugsink"),
    ("github.com/gpac/gpac", "github.com/enocknt/gpac"),
    ("github.com/grpc/grpc", "github.com/akka/akka-http"),
    ("github.com/grpc/grpc-java", "github.com/akka/akka-http github.com/grpc/grpc"),
    ("github.com/helm/helm", "github.com/fluxcd/flux2"),
    ("github.com/imagemagick/imagemagick", "github.com/dlemstra/magick.net"),
    ("github.com/imagemagick/imagemagick6", "github.com/dlemstra/magick.net"),
    ("github.com/istio/istio", "github.com/akka/akka-http github.com/andybalholm/brotli github.com/golang/go"),
    ("github.com/jenkinsci/jenkins", "github.com/akka/akka-http"),
    ("github.com/jtesta/ssh-audit", "github.com/eugeny/russh"),
    ("github.com/krb5/krb5", "github.com/heimdal/heimdal"),
    ("github.com/kubernetes/kubernetes", "github.com/kubernetes-csi/csi-proxy github.com/kubernetes/apiserver github.com/kubernetes/client-go github.com/kubernetes/ingress-nginx github.com/kubernetes/kubelet"),
    ("github.com/libressl/portable", "github.com/libressl/openbsd"),
    ("github.com/libssh2/libssh2", "github.com/eugeny/russh"),
    ("github.com/lxc/incus", "github.com/canonical/lxd"),
    ("github.com/mackron/miniaudio", "github.com/mackron/dr_libs"),
    ("github.com/mariadb/server", "github.com/aws/audit-plugin-for-mysql"),
    ("github.com/merbanan/rtl_433", "github.com/dd32/rtl_433"),
    ("github.com/meta/proxygen", "github.com/akka/akka-http"),
    ("github.com/meta/redex", "github.com/facebook/redex"),
    ("github.com/micropython/micropython", "github.com/dpgeorge/micropython github.com/jimmo/micropython"),
    ("github.com/mkj/dropbear", "github.com/eugeny/russh"),
    ("github.com/mruby/mruby", "github.com/makesoftwaresafe/mruby"),
    ("github.com/mystenlabs/sui", "github.com/aptos-labs/aptos-core"),
    ("github.com/nats-io/nats-streaming-server", "github.com/nats-io/nats-server"),
    ("github.com/nghttp2/nghttp2", "github.com/akka/akka-http github.com/envoyproxy/envoy"),
    ("github.com/nginx/nginx", "github.com/akka/akka-http"),
    ("github.com/nodejs/node", "github.com/akka/akka-http github.com/andybalholm/brotli"),
    ("github.com/openbao/openbao", "github.com/go-viper/mapstructure github.com/hashicorp/vault"),
    ("github.com/openfga/openfga", "github.com/openfga/helm-charts"),
    ("github.com/openpubkey/opkssh", "github.com/openpubkey/openpubkey"),
    ("github.com/openresty/luajit2", "github.com/luajit/luajit"),
    ("github.com/opensearch-project/opensearch", "github.com/opensearch-project/anomaly-detection"),
    ("github.com/openssh/openssh-portable", "github.com/eugeny/russh github.com/openbsd/src github.com/openela-main/openssh"),
    ("github.com/openssl/openssl", "github.com/nodejs/node"),
    ("github.com/p7zip-project/p7zip", "github.com/andybalholm/brotli github.com/ip7z/7zip"),
    ("github.com/pdm-project/pdm", "github.com/frostming/unearth"),
    ("github.com/perl/perl5", "github.com/andk/cpanpm github.com/chansen/p5-http-tiny github.com/jkeenan/file-path"),
    ("github.com/pjsip/pjproject", "github.com/asterisk/asterisk"),
    ("github.com/podman-container-tools/podman", "github.com/containers/netavark"),
    ("github.com/powershell/powershell", "github.com/dotnet/core"),
    ("github.com/proftpd/proftpd", "github.com/eugeny/russh"),
    ("github.com/qt/qtbase", "github.com/qt/qt5"),
    ("github.com/quickjs-ng/quickjs", "github.com/bellard/quickjs github.com/paralin/quickjs"),
    ("github.com/radareorg/radare2", "github.com/mengzhisuoliu/radare2 github.com/oldzhu/radare2 github.com/phix33/radare2"),
    ("github.com/renovatebot/renovate", "github.com/nodemailer/nodemailer"),
    ("github.com/rofl0r/proxychains-ng", "github.com/httpsgithu/proxychains-ng"),
    ("github.com/romkatv/powerlevel10k", "github.com/romkatv/gitstatus"),
    ("github.com/rusq/slackdump", "github.com/rusq/fsadapter"),
    ("github.com/rust-lang/rust", "github.com/rust-lang/cargo"),
    ("github.com/samba-team/samba", "github.com/heimdal/heimdal"),
    ("github.com/semgrep/semgrep", "github.com/coala/git-url-parse"),
    ("github.com/stackrox/stackrox", "github.com/akka/akka-http github.com/axios/axios github.com/eugeny/russh github.com/immutable-js/immutable-js github.com/mholt/archiver"),
    ("github.com/tencent/rapidjson", "github.com/fmalita/rapidjson"),
    ("github.com/tesseract-ocr/tesseract", "github.com/danbloomberg/leptonica"),
    ("github.com/traefik/traefik", "github.com/akka/akka-http github.com/golang/go"),
    ("github.com/valkey-io/valkey", "github.com/redis/redis"),
    ("github.com/vim/vim", "github.com/neovim/neovim"),
    ("github.com/voidzero-dev/vite-plus", "github.com/vitejs/vite"),
    ("github.com/wildfly/wildfly", "github.com/wildfly-security/wildfly-elytron"),
    ("gitlab.com/gitlab-org/gitlab-runner", "github.com/gitlabhq/gitlab-runner"),
    ("gitlab.com/gpsd/gpsd", "github.com/ntpsec/gpsd"),
    ("gitlab.com/libtiff/libtiff", "gitlab.com/gitlab-org/build/omnibus-mirror/libtiff"),
    ("gitlab.freedesktop.org/freetype/freetype", "github.com/aseprite/freetype2"),
    ("gitlab.freedesktop.org/xorg/lib/libxpm", "gitlab.freedesktop.org/xorg/lib/libx11"),
    ("gitlab.gnome.org/gnome/gegl", "github.com/gnome/gimp"),
    ("gitlab.gnome.org/gnome/libxslt", "github.com/gnome/libxml2"),
    ("sourceware.org/git/binutils-gdb", "gitlab.com/gnutools/binutils-gdb"),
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
        // Those of FERRO: who builds them is not the project.
        let built = "https://github.com/astral-sh/python-build-standalone";
        for name in ["python", "python3.12"] {
            assert_eq!(python, shown(name, &[built]), "{name}");
        }
        // `openjdk@8` is 1.8.0-402, where entries say 8u402.
        for name in ["openjdk", "openjdk@8", "openjdk@21"] {
            let source = "https://github.com/openjdk/jdk8u/archive/jdk8u402-ga.tar.gz";
            assert!(shown(name, &[source]).is_empty(), "{name}");
        }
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
                "https://github.com/gnome/libxslt",
                "https://github.com/gnome/libxml2",
                "https://gitlab.gnome.org/gnome/libxslt",
            ]
        );
        let ffmpeg = asked(&Project::repository("github.com/ffmpeg/ffmpeg"));
        assert!(ffmpeg.contains(&"https://git.ffmpeg.org/ffmpeg".to_owned()));
        let crates = Project::new("crates.io", "ripgrep");
        assert_eq!(asked(&crates), ["ripgrep"]);
    }

    #[test]
    fn a_program_of_go_is_asked_for_by_its_address() {
        let names = |name: &str, address: &str| -> Vec<String> {
            let modules = modules(name, &[address]);
            modules.into_iter().map(|module| module.name).collect()
        };
        // No table has goreleaser: its module is named by its address, one a line.
        let goreleaser = names("goreleaser", "https://github.com/goreleaser/goreleaser.git");
        assert_eq!(goreleaser[0], "github.com/goreleaser/goreleaser");
        for line in ["v2", "v12"] {
            let module = format!("github.com/goreleaser/goreleaser/{line}");
            assert!(goreleaser.contains(&module), "{line}: {goreleaser:?}");
        }
        // Names are kept as they are written: that is how the service has them.
        let task = names(
            "go-task",
            "https://github.com/Masterminds/glide/archive/v1.zip",
        );
        assert!(task.contains(&"github.com/Masterminds/glide".to_owned()));
        assert!(names("tool", "https://example.com/tool.tgz").is_empty());
        // What `/v3` says is said of 3 alone, and without a number, of 0 and 1.
        let line = |name: &str| Project::new("Go", name).line().map(str::to_owned);
        assert_eq!(line("github.com/a/b/v3").as_deref(), Some("3"));
        assert_eq!(line("github.com/a/b").as_deref(), Some("1"));
        assert_eq!(Project::new("npm", "b").line(), None);
    }

    #[test]
    fn a_program_in_a_registry_under_another_name_is_asked_for_there() {
        let forge = |path: &str| format!("https://github.com/{path}/archive/v1.tar.gz");
        for (name, path, expected) in [
            ("bun", "oven-sh/bun", "npm bun"),
            ("jj", "jj-vcs/jj", "crates.io jj-cli"),
            ("pnpm", "pnpm/pnpm", "npm pnpm"),
        ] {
            let shown = shown(name, &[&forge(path)]);
            assert!(shown.contains(&expected.to_owned()), "{name}: {shown:?}");
        }
    }
}
