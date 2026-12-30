//! The services whose formula chooses their name.

use super::*;

fn linked(machine: &Machine, keg: &Keg) {
    let opt = machine.prefix.opt(&keg.name);
    fs::create_dir_all(opt.parent().unwrap()).unwrap();
    let _ = fs::remove_file(&opt);
    std::os::unix::fs::symlink(&keg.path, &opt).unwrap();
}

#[test]
fn a_service_with_a_name_of_its_own_can_be_stopped() {
    for linux in [false, true] {
        let machine = Machine::new(linux);
        let (service, keg) = machine.package(
            "agent",
            json!({
                "service_run_args": [["$HOMEBREW_PREFIX/opt/agent/bin/agent"]],
                "service_name_args": {":macos": "com.acme.agent", ":linux": "acme-agent"},
            }),
        );
        linked(&machine, &keg);
        machine.manager.start(&service, &keg).unwrap();
        let state = machine.manager.state("agent");
        assert!(
            matches!(state, State::Running { .. }),
            "linux: {linux}, {state:?}"
        );
        // Nothing to move from another name.
        assert!(machine.manager.registered().iter().all(|r| !r.legacy));
        assert!(machine.manager.stop("agent").unwrap());
        assert!(machine.manager.registered().is_empty());
    }
}

#[test]
fn a_service_named_by_the_formula_of_a_tap_can_be_stopped() {
    use crate::elsewhere::{Item, System, read};
    let machine = Machine::new(false);
    let tag = crate::Tag::of(
        ferro_model::Platform {
            os: ferro_model::Os::Macos,
            arch: ferro_model::Arch::Aarch64,
        },
        Some("26.0"),
    )
    .unwrap();
    let text = "class Agent < Formula\n  version \"2.0\"\n  url \"https://example.com/a.tar.gz\"\n  \
                sha256 \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n  \
                def install\n    bin.install \"agent\"\n  end\n  service do\n    \
                name macos: \"com.acme.agent\"\n    run [opt_bin/\"agent\"]\n    keep_alive true\n  end\nend\n";
    let system = System {
        tag: &tag,
        prefix: &machine.prefix,
        avx2: true,
        macos: Some("26.0"),
        tap: None,
    };
    let Item::Package(package) = read("agent", text, &system).unwrap() else {
        panic!()
    };
    let keg = machine.prefix.keg("agent", "2.0");
    fs::create_dir_all(&keg.path).unwrap();
    let service =
        Service::read(&package.formula, &machine.prefix, machine.dir.path(), false).unwrap();
    write_into_keg(&service, &keg, false).unwrap();
    linked(&machine, &keg);
    machine.manager.start(&service, &keg).unwrap();
    let stopped = machine.manager.stop("agent").unwrap();
    let left = machine.registered("com.acme.agent.plist").exists();
    assert!(
        stopped && !left,
        "stopped: {stopped}, com.acme.agent.plist still in LaunchAgents: {left}"
    );
}

/// The version before had another name, and it is that one that runs.
#[test]
fn a_service_whose_name_changed_goes_on_under_the_new_one() {
    let machine = Machine::new(false);
    let of = |label: &str| {
        json!({
            "service_run_args": [["$HOMEBREW_PREFIX/opt/agent/bin/agent"]],
            "service_name_args": {":macos": label},
        })
    };
    let (service, keg) = machine.package("agent", of("com.acme.old"));
    linked(&machine, &keg);
    machine.manager.start(&service, &keg).unwrap();
    let old = keg;
    let (service, _) = machine.package("agent", of("com.acme.new"));
    let keg = machine.prefix.keg("agent", "3.0");
    fs::create_dir_all(&keg.path).unwrap();
    fs::remove_file(old.path.join("com.acme.new.plist")).unwrap();
    write_into_keg(&service, &keg, false).unwrap();
    linked(&machine, &keg);
    machine.manager.restart(&service, &keg).unwrap();
    let there = |label: &str| machine.registered(&format!("{label}.plist")).exists();
    assert!(!there("com.acme.old") && there("com.acme.new"));
    // A file of somebody else that speaks of the prefix is nobody's service.
    let other = machine.registered("com.other.plist");
    fs::write(
        &other,
        format!("{}/bin/agent", machine.prefix.opt("agent").display()),
    )
    .unwrap();
    assert!(machine.manager.stop("agent").unwrap());
    assert!(other.exists() && !there("com.acme.new"));
}
