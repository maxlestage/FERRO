//! The steps that are a whole procedure for one package: its compiler, its locales, its
//! database (`install_steps/formula_actions.rb` in Homebrew).

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::command::Call;
use super::{
    Attempt, Database, Runner, because, children, copy_tree, directory, dylib, link, link_relative,
    move_to, parent, replace, text, write,
};
use crate::fs::{is_link, is_real_dir, present, remove_any};
use crate::glob::{escape, glob};

/// Where Apple's compilation tools are.
const DEVELOPER: &str = "/Library/Developer/CommandLineTools/SDKs";

impl Runner<'_> {
    fn major_minor(&self) -> String {
        self.version().2
    }

    /// Gives a library of macOS the name other programs know it by.
    pub(super) fn change_dylib_id(&mut self, path: &Path, id: &str) -> Attempt {
        let library = fs::read(path).map_err(because("read", path))?;
        let changed = dylib::with_id(&library, id).ok_or_else(|| {
            format!(
                "the name of {} cannot be changed: it is not a library, or has no room for it",
                path.display()
            )
        })?;
        if changed == library {
            return Ok(());
        }
        let mode = fs::metadata(path)
            .map_err(because("read", path))?
            .permissions();
        let set = |mode: u32| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
                .map_err(because("change the permissions of", path))
        };
        set(mode.mode() | 0o200)?;
        write(path, &changed)?;
        let mut signed = Ok(());
        // Apple's processors refuse a program whose signature is not of its content.
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            let mut args: Vec<OsString> = [
                "--sign",
                "-",
                "--force",
                "--preserve-metadata=entitlements,requirements,flags,runtime",
            ]
            .iter()
            .map(OsString::from)
            .collect();
            args.push(path.into());
            signed = self.start(Path::new("/usr/bin/codesign"), args).map(drop);
            if signed.is_err() {
                // Else it could not be used, and the next time would find it done.
                write(path, &library)?;
            }
        }
        set(mode.mode())?;
        signed
    }

    /// Creates the databases of a server, once: a directory with anything in it holds
    /// the user's data, or someone else's.
    pub(super) fn init_data_dir(
        &mut self,
        path: &Path,
        using: Database,
        locale: Option<&str>,
    ) -> Attempt {
        directory(path)?;
        let (marker, program) = match using {
            Database::PostgresqlInitdb => ("PG_VERSION", "initdb"),
            Database::MysqlInitialize => ("mysql/general_log.CSM", "mysqld"),
            Database::MariadbInstallDb => ("mysql/user.frm", "mysql_install_db"),
        };
        if path.join(marker).exists() {
            return Ok(());
        }
        let there = children(path)?;
        if there.iter().any(|p| !p.ends_with(".DS_Store")) {
            self.messages.push(format!(
                "{} is not empty: it was left as it is, and no database was created in it",
                path.display()
            ));
            return Ok(());
        }
        let data = text(path)?;
        let options = |first: &str, user: &str, keg: &str| -> Vec<OsString> {
            vec![
                first.into(),
                format!("--user={user}").into(),
                format!("--basedir={keg}").into(),
                format!("--datadir={data}").into(),
                "--tmpdir=/tmp".into(),
            ]
        };
        let args = match using {
            Database::PostgresqlInitdb => vec![
                format!("--locale={}", locale.unwrap_or("en_US.UTF-8")).into(),
                "-E".into(),
                "UTF-8".into(),
                path.into(),
            ],
            Database::MysqlInitialize => options(
                "--initialize-insecure",
                self.user()?,
                &text(&self.context.keg.path)?,
            ),
            Database::MariadbInstallDb => {
                options("--verbose", self.user()?, &text(&self.context.keg.path)?)
            }
        };
        let result = self.call(&Call {
            program: self.keg("bin").join(program),
            args,
            no_temp: using != Database::PostgresqlInitdb,
            ..Call::default()
        });
        if result.is_err() {
            // It was empty: what a creation that failed left would prevent the next one.
            for path in children(path)? {
                let _ = remove_any(&path);
            }
        }
        result.map(drop)
    }

    /// Unpacks a program that comes compressed because changing its paths would damage
    /// it.
    pub(super) fn install_gzipped(&mut self, source: &Path, target: &Path) -> Attempt {
        if !source.exists() {
            return Ok(());
        }
        let program = self.call(&Call {
            program: "gzip".into(),
            args: vec!["-dc".into()],
            stdin: Some(source.to_path_buf()),
            ..Call::default()
        })?;
        if !is_real_dir(target) {
            remove_any(target).map_err(because("remove", target))?;
        }
        write(target, &program)?;
        chmod(target, 0o755)?;
        fs::remove_file(source).map_err(because("remove", source))
    }

    /// Tells `gcc` where the libraries are: those of the prefix, then the system's.
    pub(super) fn configure_gcc(&mut self) -> Attempt {
        if !self.context.linux {
            return Ok(());
        }
        let root = text(self.root())?;
        let major = self.version().1;
        let gcc = self.keg("bin").join(format!("gcc-{major}"));
        let library = self.ask(&gcc, &["-print-libgcc-file-name"])?;
        // Only its name when it is not found: the files would go in any directory.
        let libgcc = Path::new(&library)
            .parent()
            .filter(|directory| directory.is_absolute())
            .ok_or_else(|| format!("`gcc-{major}` does not find its library `{library}`"))?;
        let own = self.context.prefix.opt("glibc");
        let own = (!self.context.prefix.kegs("glibc").is_empty()).then_some(own);

        let mut headers = vec![self.root().join("include")];
        let starts = if let Some(glibc) = &own {
            headers.push(glibc.join("include"));
            Some(glibc.join("lib"))
        } else {
            let target = self.ask(&gcc, &["-print-multiarch"])?;
            headers.push(Path::new("/usr/include").join(&target));
            headers.push("/usr/include".into());
            // Homebrew asks the compiler of the system, which may not be there.
            [
                Path::new("/usr/lib").join(&target),
                "/usr/lib64".into(),
                "/usr/lib".into(),
            ]
            .into_iter()
            .find(|directory| directory.join("crti.o").exists())
        };
        let Some(starts) = starts else {
            self.messages.push(format!(
                "`gcc-{major}` cannot link programs yet: the development files of the C \
                 library are missing (`libc6-dev` on Debian and Ubuntu, `glibc-devel` on \
                 Fedora). Programs that only use its libraries are not concerned."
            ));
            return Ok(());
        };
        for object in glob(&format!("{}/*crt?.o", escape(&text(&starts)?))) {
            let name = object.file_name().unwrap_or_default();
            link(&object, &libgcc.join(name), true)?;
        }

        let (specs, original) = (libgcc.join("specs"), libgcc.join("specs.orig"));
        for path in [&specs, &original] {
            // While it is there, `gcc` says it instead of its own.
            remove_any(path).map_err(because("remove", path))?;
        }
        let default = self.start(&gcc, ["-dumpspecs"])?;
        write(&original, &default)?;
        let content = specs_of(
            &String::from_utf8_lossy(&default),
            &SpecsFor {
                root: &root,
                major: major.parse().unwrap_or(0),
                current: self.name() == "gcc",
                headers: &headers,
                libgcc,
                glibc: own.map(|p| p.join("lib")).as_deref(),
            },
        );
        write(&specs, content.as_bytes())
    }

    /// The locales of the user, for the C library of the prefix.
    pub(super) fn configure_glibc(&mut self) -> Attempt {
        directory(&self.keg("lib/locale"))?;
        let own = "en_US.UTF-8";
        let environment = std::env::vars_os().filter_map(|(name, value)| {
            Some((name.into_string().ok()?, value.into_string().ok()?))
        });
        let mut locales = locales(environment, self.name() != "glibc");
        locales.retain(|locale| locale != own);
        locales.insert(0, own.to_owned());
        let program = self.keg("bin/localedef");
        for locale in locales {
            let (language, charmap) = match locale.split_once('.') {
                Some((language, "utf8")) => (language, Some("UTF-8")),
                Some((language, charmap)) => (language, Some(charmap)),
                None => (locale.as_str(), None),
            };
            let mut args = vec!["-i", language];
            args.extend(charmap.iter().flat_map(|charmap| ["-f", *charmap]));
            args.push(&locale);
            match self.start(&program, args) {
                Ok(_) => {}
                Err(problem) if locale == own => return Err(problem),
                // A setting of the user that the C library does not have is no reason
                // to go without it.
                Err(_) => self.messages.push(format!(
                    "the locale `{locale}` of your settings could not be created for glibc"
                )),
            }
        }
        for (source, target) in [
            ("/etc/localtime", self.root().join("etc/localtime")),
            ("/usr/share/zoneinfo", self.keg("share/zoneinfo")),
        ] {
            if Path::new(source).exists() && !present(&target) {
                link(Path::new(source), &target, false)?;
            }
        }
        Ok(())
    }

    /// Tells the compilers of LLVM where Apple's headers are.
    pub(super) fn configure_clang(&mut self) -> Attempt {
        if self.context.linux {
            return Ok(());
        }
        let first = |text: String| text.split('.').next().unwrap_or_default().to_owned();
        let macos = first(self.ask(Path::new("/usr/bin/sw_vers"), &["-productVersion"])?);
        let kernel = first(self.ask(Path::new("/usr/bin/uname"), &["-r"])?);
        clang_files(&self.root().join("etc/clang"), &macos, &kernel)
    }

    /// The directories of `pear` and `pecl`, shared by the versions of PHP to come.
    pub(super) fn configure_php(&mut self) -> Attempt {
        let version = self.major_minor();
        let pear = self.keg("share").join(self.name()).join("pear");
        let channels = [pear.join(".channels"), pear.join(".channels/.alias")];
        let mut files: Vec<PathBuf> = [".depdblock", ".filemap", ".depdb", ".lock"]
            .iter()
            .map(|name| pear.join(name))
            .collect();
        for channel in channels.iter().filter(|c| c.is_dir()) {
            chmod(channel, 0o755)?;
            files.extend(children(channel)?);
        }
        for file in files.iter().filter(|f| f.is_file()) {
            chmod(file, 0o644)?;
        }

        let pecl = self.root().join("lib/php/pecl");
        directory(&pecl)?;
        let own = self.keg("pecl");
        if is_link(&own) || !own.exists() {
            link(&pecl, &own, true)?;
        }
        let extensions = self.ask(&self.keg("bin/php-config"), &["--extension-dir"])?;
        let extensions = Path::new(&extensions)
            .file_name()
            .ok_or("`php-config` does not say where the extensions are")?;
        directory(&pecl.join(extensions))?;

        let shared = self.root().join("share").join(if self.name() == "php" {
            "pear".to_owned()
        } else {
            format!("pear@{version}")
        });
        parent(&shared)?;
        // The user may keep it elsewhere, with a link to it here.
        let real = shared.canonicalize().unwrap_or_else(|_| shared.clone());
        copy_tree(&pear, &real, true).map_err(because("write", &shared))?;
        let opt = self.context.prefix.opt(self.name());
        let etc = self.root().join("etc/php").join(&version);
        let program = self.keg("bin/pear");
        for (key, value, make) in [
            ("php_ini", etc.join("php.ini"), false),
            ("php_dir", shared.clone(), true),
            ("doc_dir", shared.join("doc"), true),
            ("ext_dir", pecl.join(extensions), true),
            ("bin_dir", opt.join("bin"), false),
            ("data_dir", shared.join("data"), true),
            ("cfg_dir", shared.join("cfg"), true),
            ("www_dir", shared.join("htdocs"), true),
            ("man_dir", self.root().join("share/man"), false),
            ("test_dir", shared.join("test"), true),
            ("php_bin", opt.join("bin/php"), false),
        ] {
            if make {
                directory(&value)?;
            }
            let args = [
                "config-set".into(),
                key.into(),
                value.into(),
                "system".into(),
            ];
            self.start::<OsString>(&program, args)?;
        }
        // The only step that needs the network: PHP works without it.
        if self.start(&program, ["update-channels"]).is_err() {
            self.messages.push(
                "the channels of PEAR could not be updated: run `pear update-channels`".to_owned(),
            );
        }

        directory(&etc.join("conf.d"))?;
        let cache = opt.join("lib/php").join(extensions).join("opcache.so");
        // Part of PHP itself since 8.5.
        if !cache.exists() {
            return Ok(());
        }
        let settings = etc.join("conf.d/ext-opcache.ini");
        let line = format!("zend_extension=\"{}\"", text(&cache)?);
        let content = match fs::read(&settings) {
            Ok(old) => replace(&old, r"^[^\S\n]*zend_extension\s*=.*$", &line, true, false)?.0,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                format!("[opcache]\n{line}\n").into_bytes()
            }
            Err(e) => return Err(because("read", &settings)(e)),
        };
        write(&settings, &content)
    }

    /// Installs `pip` and what comes with it in the `site-packages` of the prefix, which
    /// stays when Python is updated.
    pub(super) fn bootstrap_cpython(&mut self) -> Attempt {
        let version = self.major_minor();
        let python = format!("python{version}");
        let site = self.root().join("lib").join(&python).join("site-packages");
        let library = if self.context.linux {
            self.keg("lib").join(&python)
        } else {
            self.keg("Frameworks/Python.framework/Versions")
                .join(&version)
                .join("lib")
                .join(&python)
        };
        directory(&site)?;
        let own = library.join("site-packages");
        remove_any(&own).map_err(because("remove", &own))?;
        link_relative(&site, &own)?;
        let here = escape(&text(&site)?);
        for old in glob(&format!(
            "{here}/{{sitecustomize.py[co],{{setuptools,distribute,pip,wheel}}{{[-_.][0-9]*,}}}}"
        )) {
            remove_any(&old).map_err(because("remove", &old))?;
        }

        let bin = self.keg("bin");
        let program = bin.join(&python);
        self.start(&program, ["-Im", "ensurepip"])?;
        let bundled = library.join("ensurepip/_bundled");
        let mut target = OsString::from("--target=");
        target.push(&site);
        let mut args: Vec<OsString> = [
            "-Im",
            "pip",
            "install",
            "-v",
            "--no-deps",
            "--no-index",
            "--upgrade",
            "--isolated",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        args.push(target);
        for (directory, name) in [
            (&bundled, "setuptools"),
            (&bundled, "pip"),
            (&self.keg("libexec"), "wheel"),
        ] {
            let pattern = format!("{}/{name}-*-py3-none-any.whl", escape(&text(directory)?));
            match glob(&pattern).as_slice() {
                [wheel] => args.push(wheel.into()),
                found => {
                    return Err(format!(
                        "there should be one version of `{name}` in {}, not {}",
                        directory.display(),
                        found.len()
                    ));
                }
            }
        }
        self.start(&program, args)?;

        let scripts = site.join("bin");
        for script in children(&scripts)? {
            move_to(&script, &bin, true)?;
        }
        fs::remove_dir(&scripts).map_err(because("remove", &scripts))?;
        for name in ["pip", "pip3"] {
            let path = bin.join(name);
            remove_any(&path).map_err(because("remove", &path))?;
        }
        let (pip, wheel) = (format!("pip{version}"), format!("wheel{version}"));
        move_to(&bin.join("wheel"), &bin.join(&wheel), true)?;
        for (short, long) in [
            ("pip", &pip),
            ("pip3", &pip),
            ("wheel", &wheel),
            ("wheel3", &wheel),
        ] {
            let real = bin.join(long);
            let real = real.canonicalize().map_err(because("read", &real))?;
            link_relative(&real, &self.keg("libexec/bin").join(short))?;
        }
        for name in [&wheel, &pip] {
            link_relative(&bin.join(name), &self.root().join("bin").join(name))?;
        }
        let activation = escape(&text(&library.join("venv/scripts"))?);
        for path in glob(&format!("{activation}/**/*")) {
            if path.is_file() {
                super::set_permissions(&path, "u+w", false)?;
            }
        }
        if version == "3.9" {
            self.configure_distutils(&library, &site)?;
        }
        Ok(())
    }

    /// Where Python 3.9 compiles and installs modules.
    fn configure_distutils(&mut self, library: &Path, site: &Path) -> Attempt {
        let root = text(self.root())?;
        let list = |name: &str| {
            format!("{root}/{name}:{root}/opt/openssl@3/{name}:{root}/opt/sqlite/{name}")
        };
        let settings = format!(
            "[install]\nprefix={root}\n[build_ext]\ninclude_dirs={}\nlibrary_dirs={}\n",
            list("include"),
            list("lib")
        );
        write(
            &library.join("distutils/distutils.cfg"),
            settings.as_bytes(),
        )?;
        let file = site.join("setuptools/_distutils/command/_framework_compat.py");
        let old = fs::read(&file).map_err(because("read", &file))?;
        let (new, count) = replace(
            &old,
            r"^(\s+homebrew_prefix\s+=\s+).*",
            &format!(r"\1'{root}'"),
            true,
            false,
        )?;
        if count == 0 {
            return Err(format!("{} is not as expected", file.display()));
        }
        write(&file, &new)
    }
}

fn chmod(path: &Path, mode: u32) -> Attempt {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(because("change the permissions of", path))
}

/// The locales the user's settings name; `C` is always there, and so is `C.UTF-8` in
/// recent versions, which the old ones do not know.
fn locales(environment: impl Iterator<Item = (String, String)>, old: bool) -> Vec<String> {
    let mut locales: Vec<String> = environment
        .filter(|(name, _)| name == "LANG" || name.starts_with("LC_"))
        .map(|(_, value)| value)
        .filter(|value| !matches!(value.as_str(), "" | "C" | "POSIX"))
        .filter(|value| !(old && value.starts_with("C.")))
        // Also the name of a file to come.
        .filter(|value| !value.contains('/') && !value.starts_with('-'))
        .collect();
    locales.sort();
    locales.dedup();
    locales
}

fn clang_files(directory: &Path, macos: &str, kernel: &str) -> Attempt {
    let content = format!("-isysroot {DEVELOPER}/MacOSX{macos}.sdk\n");
    let files: Vec<PathBuf> = [format!("darwin{kernel}"), format!("macosx{macos}")]
        .iter()
        .flat_map(|system| {
            ["arm64", "x86_64", "aarch64"]
                .map(|arch| directory.join(format!("{arch}-apple-{system}.cfg")))
        })
        .collect();
    // Kept when they are all there: the user may have changed them.
    if files.iter().all(|file| file.exists()) {
        return Ok(());
    }
    files
        .iter()
        .try_for_each(|file| write(file, content.as_bytes()))
}

struct SpecsFor<'a> {
    root: &'a str,
    major: u32,
    /// `gcc` itself, not one of its versioned packages.
    current: bool,
    headers: &'a [PathBuf],
    libgcc: &'a Path,
    /// The libraries of the `glibc` package, when it is used.
    glibc: Option<&'a Path>,
}

/// The settings of `gcc` (`gcc -dumpspecs`) with those of the prefix, exactly as
/// Homebrew writes them: two empty lines in a row are an error for `gcc`.
fn specs_of(default: &str, with: &SpecsFor<'_>) -> String {
    let SpecsFor { root, major, .. } = with;
    let include = with
        .headers
        .iter()
        .map(|path| format!("-idirafter {}", path.display()))
        .collect::<Vec<_>>()
        .join(" ");
    let libraries = if with.current {
        format!("{root}/lib/gcc/current")
    } else {
        format!("{root}/lib/gcc/{major}")
    };
    let link = match with.glibc {
        Some(glibc) => format!(
            "-nostdlib -L{} -L{}",
            with.libgcc.display(),
            glibc.display()
        ),
        None => "+".to_owned(),
    };
    let (flag, block) = if *major >= 11 {
        (
            String::new(),
            format!("\n*homebrew_rpath:\n-rpath {root}/lib\n"),
        )
    } else {
        (format!(" -rpath {root}/lib"), String::new())
    };
    let specs = format!(
        "{default}\
         *cpp_unique_options:\n\
         + -isysroot {root}/nonexistent {include}\n\n\
         *link_libgcc:\n\
         {link} -L{libraries} -L{root}/lib\n\n\
         *link:\n\
         + --dynamic-linker {root}/lib/ld.so -rpath {libraries}{flag}\n\
         {block}\n"
    );
    if *major >= 11 {
        specs.replace(" %o ", " %o %(homebrew_rpath) ")
    } else {
        specs
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn gcc_gets_the_settings_of_homebrew() {
        let headers = [PathBuf::from("/p/include"), PathBuf::from("/usr/include")];
        let mut with = SpecsFor {
            root: "/p",
            major: 16,
            current: true,
            headers: &headers,
            libgcc: Path::new("/p/Cellar/gcc/16/lib/gcc"),
            glibc: None,
        };
        assert_eq!(
            specs_of("*link_command:\n%{x} %o %{y}\n\n", &with),
            "*link_command:\n%{x} %o %(homebrew_rpath) %{y}\n\n\
             *cpp_unique_options:\n\
             + -isysroot /p/nonexistent -idirafter /p/include -idirafter /usr/include\n\n\
             *link_libgcc:\n+ -L/p/lib/gcc/current -L/p/lib\n\n\
             *link:\n+ --dynamic-linker /p/lib/ld.so -rpath /p/lib/gcc/current\n\n\
             *homebrew_rpath:\n-rpath /p/lib\n\n"
        );
        with.major = 9;
        with.current = false;
        with.glibc = Some(Path::new("/p/opt/glibc/lib"));
        let old = specs_of("%o x %o \n", &with);
        assert!(old.starts_with("%o x %o \n*cpp"));
        assert!(old.contains(
            "\n-nostdlib -L/p/Cellar/gcc/16/lib/gcc -L/p/opt/glibc/lib -L/p/lib/gcc/9 -L/p/lib\n"
        ));
        assert!(
            old.ends_with("/p/lib/ld.so -rpath /p/lib/gcc/9 -rpath /p/lib\n\n"),
            "{old}"
        );
    }

    #[test]
    fn locales_come_from_the_settings() {
        let environment = |old| {
            let variables = [
                ("LANG", "fr_FR.UTF-8"),
                ("LC_ALL", "C"),
                ("LC_TIME", "C.UTF-8"),
                ("LC_CTYPE", "fr_FR.UTF-8"),
                ("LC_X", "../../x"),
                ("LANGUAGE", "de"),
            ];
            let variables = variables.map(|(a, b)| (a.to_owned(), b.to_owned()));
            locales(variables.into_iter(), old)
        };
        assert_eq!(environment(false), ["C.UTF-8", "fr_FR.UTF-8"]);
        assert_eq!(environment(true), ["fr_FR.UTF-8"]);
    }

    #[test]
    fn clang_is_told_where_the_headers_are() {
        let dir = TempDir::new("brew-clang");
        let etc = dir.path().join("etc/clang");
        clang_files(&etc, "26", "25").unwrap();
        assert_eq!(fs::read_dir(&etc).unwrap().count(), 6);
        let file = etc.join("arm64-apple-darwin25.cfg");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "-isysroot /Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk\n"
        );
        fs::write(&file, "mine").unwrap();
        clang_files(&etc, "26", "25").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    }
}
