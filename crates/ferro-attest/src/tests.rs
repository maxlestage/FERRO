//! Real attestations, published by real projects: npm (sigstore-js) and PyPI
//! (sigstore-python), checked against the shipped roots of trust.

use super::*;

const NPM_5: &str = include_str!("../tests/fixtures/npm-sigstore-5.0.1.json");
const NPM_3: &str = include_str!("../tests/fixtures/npm-sigstore-3.0.0.json");
const PYPI: &str = include_str!("../tests/fixtures/pypi-sigstore-4.6.0.tar.gz.json");
/// What FERRO's own CI signed when it published 0.39.0 for Linux.
const FERRO: &str = include_str!("../tests/fixtures/ferro-linux-x86_64.tar.gz.sigstore.json");
const TARBALL_5: &[u8] = include_bytes!("../tests/fixtures/sigstore-5.0.1.tgz");

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn npm_3() -> Digests {
    Digests {
        sha256: vec![0; 32],
        sha512: Some(hex(
            "3c73227e187710de25a0c7070b3ea5deffe5bb3813df36bef5ff2cb9b1a078c3636c98f31f8223fd8a17dc6beefa46a8b894489557531c70911000d87fe66d78",
        )),
    }
}

fn pypi() -> Digests {
    Digests::sha256_hex("dc9a7bd0e35ee381a6f70281f520f858d12b34a997c023f7dec835c0095a5067").unwrap()
}

#[test]
fn the_shipped_roots_of_trust_read() {
    let trust = TrustRoot::sigstore();
    assert!(trust.authorities.len() >= 2);
    assert!(
        trust
            .logs
            .iter()
            .any(|log| matches!(log.key, PublicKey::P256(_)))
    );
}

#[test]
fn an_npm_provenance_is_verified_and_says_where_it_was_built() {
    let trust = TrustRoot::sigstore();
    let (verified, problems) = verify_all(NPM_5, &Digests::of(TARBALL_5), &trust).unwrap();
    // The provenance verifies; npm's own publication attestation is signed with
    // npm's key, which FERRO does not check.
    assert_eq!(verified.len(), 1, "{problems:?}");
    assert!(matches!(problems.as_slice(), [AttestError::Unsupported(_)]));
    let attestation = &verified[0];
    assert_eq!(
        attestation.repository.as_deref(),
        Some("https://github.com/sigstore/sigstore-js")
    );
    assert!(attestation.from_repository("https://github.com/Sigstore/sigstore-js.git"));
    assert!(!attestation.from_repository("https://github.com/sigstore/sigstore-python"));
    assert_eq!(
        attestation.issuer.as_deref(),
        Some("https://token.actions.githubusercontent.com")
    );
    assert_eq!(
        attestation.predicate.as_deref(),
        Some("https://slsa.dev/provenance/v1")
    );
    assert_eq!(attestation.runner.as_deref(), Some("github-hosted"));
    assert!(
        attestation
            .signer
            .contains("/.github/workflows/release.yml@")
    );
    assert_eq!(attestation.commit.as_ref().map(String::len), Some(40));
}

#[test]
fn older_bundles_with_a_chain_and_intoto_entries_are_verified() {
    let trust = TrustRoot::sigstore();
    let (verified, _) = verify_all(NPM_3, &npm_3(), &trust).unwrap();
    assert_eq!(verified.len(), 1);
    assert!(verified[0].from_repository("https://github.com/sigstore/sigstore-js"));
}

#[test]
fn a_pypi_attestation_is_verified() {
    let trust = TrustRoot::sigstore();
    let (verified, problems) = verify_all(PYPI, &pypi(), &trust).unwrap();
    assert_eq!(verified.len(), 1, "{problems:?}");
    assert!(verified[0].from_repository("https://github.com/sigstore/sigstore-python"));
    assert_eq!(
        verified[0].predicate.as_deref(),
        Some("https://docs.pypi.org/attestations/publish/v1")
    );
}

/// The CI names the file it signs, and the name is signed with the digest: an archive of
/// the binary cannot be passed off as another file of FERRO, nor the reverse.
#[test]
fn what_the_ci_of_ferro_signs_is_verified_and_named() {
    let trust = TrustRoot::sigstore();
    let digest = "51aac7e21463a996d9562fa153450596ee1f846ee5d000a44b7c7e64b3556c7f";
    let artifact = Digests::sha256_hex(digest).unwrap();
    let (verified, problems) = verify_all(FERRO, &artifact, &trust).unwrap();
    assert_eq!(verified.len(), 1, "{problems:?}");
    assert_eq!(
        verified[0].subject.as_deref(),
        Some("ferro-linux-x86_64.tar.gz")
    );
    assert_eq!(
        verified[0].signer,
        "https://github.com/maxlestage/FERRO/.github/workflows/ci.yml@refs/heads/dev"
    );
    // The name is part of what is signed.
    let mut renamed: Value = serde_json::from_str(FERRO).unwrap();
    let statement = decoded(&renamed["dsseEnvelope"]["payload"]);
    let statement = String::from_utf8(statement)
        .unwrap()
        .replace("ferro-linux-x86_64", "ferro-catalog");
    renamed["dsseEnvelope"]["payload"] = Value::String(b64(statement.as_bytes()));
    let (verified, problems) = verify_all(&renamed.to_string(), &artifact, &trust).unwrap();
    assert!(verified.is_empty());
    assert!(matches!(problems.as_slice(), [AttestError::Invalid(_)]));
}

/// The Sigstore the tests of FERRO make up signs what the real one would, for those who
/// trust it and for nobody else.
#[test]
fn a_sigstore_made_up_is_trusted_by_its_own_root_alone() {
    let sigstore = ferro_testkit::Sigstore::new(1);
    let workflow = ferro_testkit::Workflow {
        repository: "https://github.com/someone/tool".to_owned(),
        path: ".github/workflows/ci.yml".to_owned(),
        branch: "main".to_owned(),
    };
    let bundle = sigstore.attest("tool.tar.gz", b"tool", &workflow);
    let ask = |artifact: &[u8], root: &TrustRoot| {
        verify_all(&bundle, &Digests::of(artifact), root).unwrap()
    };
    let root = TrustRoot::parse(&sigstore.trusted_root()).unwrap();
    let (verified, problems) = ask(b"tool", &root);
    assert_eq!(verified.len(), 1, "{problems:?}");
    assert_eq!(verified[0].subject.as_deref(), Some("tool.tar.gz"));
    assert_eq!(
        verified[0].signer,
        "https://github.com/someone/tool/.github/workflows/ci.yml@refs/heads/main"
    );
    assert!(verified[0].from_repository("https://github.com/someone/tool"));
    assert!(ask(b"other", &root).0.is_empty());
    assert!(ask(b"tool", &TrustRoot::sigstore()).0.is_empty());
    let other = ferro_testkit::Sigstore::new(2).trusted_root();
    assert!(
        ask(b"tool", &TrustRoot::parse(&other).unwrap())
            .0
            .is_empty()
    );
}

#[test]
fn an_attestation_of_another_artifact_is_refused() {
    let trust = TrustRoot::sigstore();
    let other = Digests::of(b"not the tarball");
    let (verified, problems) = verify_all(NPM_5, &other, &trust).unwrap();
    assert!(verified.is_empty());
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, AttestError::OtherArtifact))
    );
}

/// A bundle of the PyPI attestation, changed by `change`.
fn tampered(change: impl Fn(&mut Value)) -> Result<Attestation, AttestError> {
    let mut document: Value = serde_json::from_str(PYPI).unwrap();
    change(&mut document["attestation_bundles"][0]["attestations"][0]);
    let bundles = parse(&document.to_string()).unwrap();
    verify(&bundles[0], &pypi(), &TrustRoot::sigstore())
}

fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decoded(value: &Value) -> Vec<u8> {
    bundle::b64(value.as_str().unwrap()).unwrap()
}

#[test]
fn a_changed_statement_is_refused() {
    let error = tampered(|attestation| {
        let statement = decoded(&attestation["envelope"]["statement"]);
        let changed = String::from_utf8(statement)
            .unwrap()
            .replace("sigstore-4.6.0", "sigstore-4.6.1");
        attestation["envelope"]["statement"] = Value::String(b64(changed.as_bytes()));
    })
    .unwrap_err();
    assert!(matches!(error, AttestError::Invalid(_)), "{error}");
}

#[test]
fn a_changed_certificate_is_refused() {
    let error = tampered(|attestation| {
        let mut der = decoded(&attestation["verification_material"]["certificate"]);
        // A byte inside the signed part (an extension), not its structure.
        let at = der.len() / 2;
        der[at] ^= 1;
        attestation["verification_material"]["certificate"] = Value::String(b64(&der));
    })
    .unwrap_err();
    assert!(
        matches!(error, AttestError::Invalid(_) | AttestError::Malformed(_)),
        "{error}"
    );
}

#[test]
fn an_entry_the_log_does_not_vouch_for_is_refused() {
    let error = tampered(|attestation| {
        let entry = &mut attestation["verification_material"]["transparency_entries"][0];
        entry["integratedTime"] = Value::String("1764000000".to_owned());
    })
    .unwrap_err();
    assert!(matches!(error, AttestError::Invalid(_)), "{error}");
    let error = tampered(|attestation| {
        let entry = &mut attestation["verification_material"]["transparency_entries"][0];
        let proof = &mut entry["inclusionProof"];
        let mut hash = decoded(&proof["hashes"][0]);
        hash[0] ^= 1;
        proof["hashes"][0] = Value::String(b64(&hash));
    })
    .unwrap_err();
    assert!(matches!(error, AttestError::Invalid(_)), "{error}");
    // Without its promise, nothing dates the entry: not checked.
    let error = tampered(|attestation| {
        attestation["verification_material"]["transparency_entries"][0]
            .as_object_mut()
            .unwrap()
            .remove("inclusionPromise");
    })
    .unwrap_err();
    assert!(matches!(error, AttestError::Unsupported(_)), "{error}");
}

#[test]
fn an_attestation_without_log_entry_is_not_verified() {
    let error = tampered(|attestation| {
        attestation["verification_material"]["transparency_entries"] = Value::Array(Vec::new());
    })
    .unwrap_err();
    assert!(matches!(error, AttestError::Unsupported(_)), "{error}");
}

#[test]
fn repositories_compare_without_scheme_case_or_git_suffix() {
    assert!(same_repository(
        "https://github.com/BurntSushi/ripgrep",
        "github.com/burntsushi/ripgrep.git/"
    ));
    assert!(!same_repository(
        "https://github.com/burntsushi/ripgrep",
        "https://github.com/burntsushi/ripgrep-fork"
    ));
}

#[test]
fn attestations_are_found_where_projects_publish_them() {
    let digest = "AB".repeat(32);
    assert_eq!(
        published_at(
            "https://github.com/BurntSushi/ripgrep/releases/download/15.1.0/rg.tar.gz",
            &digest
        )
        .as_deref(),
        Some(
            format!(
                "https://api.github.com/repos/BurntSushi/ripgrep/attestations/sha256:{}",
                "ab".repeat(32)
            )
            .as_str()
        )
    );
    assert_eq!(
        published_at(
            "https://registry.npmjs.org/sigstore/-/sigstore-5.0.1.tgz",
            &digest
        )
        .as_deref(),
        Some("https://registry.npmjs.org/-/npm/v1/attestations/sigstore@5.0.1")
    );
    assert_eq!(
        published_at(
            "https://registry.npmjs.org/@sigstore/cli/-/cli-0.9.0.tgz",
            &digest
        )
        .as_deref(),
        Some("https://registry.npmjs.org/-/npm/v1/attestations/@sigstore/cli@0.9.0")
    );
    assert_eq!(
        published_at(
            "https://files.pythonhosted.org/packages/11/10/x/sigstore-4.6.0.tar.gz",
            &digest
        )
        .as_deref(),
        Some("https://pypi.org/integrity/sigstore/4.6.0/sigstore-4.6.0.tar.gz/provenance")
    );
    assert_eq!(
        published_at(
            "https://files.pythonhosted.org/packages/9f/x/Some_Tool-1.2-py3-none-any.whl",
            &digest
        )
        .as_deref(),
        Some("https://pypi.org/integrity/some-tool/1.2/Some_Tool-1.2-py3-none-any.whl/provenance")
    );
    // Elsewhere, or not a release: nowhere FERRO knows.
    let made = "https://maxlestage.github.io/FERRO/dl/made/tree-2.3.2-linux-x86_64.tar.gz";
    assert_eq!(
        published_at(made, &digest),
        Some(format!("{made}.sigstore.json"))
    );
    assert_eq!(
        published_at("https://example.org/tool.tar.gz", &digest),
        None
    );
    assert_eq!(
        published_at("https://github.com/owner/repo/archive/v1.tar.gz", &digest),
        None
    );
    assert_eq!(
        published_at("http://github.com/o/r/releases/download/1/a", &digest),
        None
    );
}

#[test]
fn an_unknown_authority_is_not_checked_rather_than_refused() {
    // Without Sigstore's authority: the same attestation can no longer be checked,
    // which is not a forgery.
    let sigstore = TrustRoot::sigstore();
    let trust = TrustRoot {
        authorities: Vec::new(),
        ..sigstore
    };
    let bundles = parse(PYPI).unwrap();
    let error = verify(&bundles[0], &pypi(), &trust).unwrap_err();
    assert!(
        matches!(&error, AttestError::Unsupported(problem) if problem.contains("sigstore.dev, sigstore-intermediate")),
        "{error}"
    );
}

#[test]
fn a_certificate_has_to_be_in_a_public_log() {
    let bundles = parse(PYPI).unwrap();
    let judged = |trust: TrustRoot| verify(&bundles[0], &pypi(), &trust);
    judged(TrustRoot::sigstore()).unwrap();
    // One that came later is not a forgery, whichever kind of log it is.
    let mut trust = TrustRoot::sigstore();
    trust.certificate_logs.truncate(1);
    let error = judged(trust);
    assert!(
        matches!(error, Err(AttestError::Unsupported(_))),
        "{error:?}"
    );
    let error = judged(TrustRoot {
        logs: Vec::new(),
        ..TrustRoot::sigstore()
    });
    assert!(
        matches!(error, Err(AttestError::Unsupported(_))),
        "{error:?}"
    );
    // Another key under the same name did not sign, nor one that was not valid then.
    let mut trust = TrustRoot::sigstore();
    let other = trust.certificate_logs[0].key.clone();
    trust.certificate_logs[1].key = other;
    let error = judged(trust);
    assert!(matches!(error, Err(AttestError::Invalid(_))), "{error:?}");
    let mut trust = TrustRoot::sigstore();
    trust.certificate_logs[1].until = Some(trust.certificate_logs[1].from + 1);
    let error = judged(trust);
    assert!(matches!(error, Err(AttestError::Invalid(_))), "{error:?}");

    // The timestamps cover all of the certificate, and are for the one who issued it.
    let genuine = Certificate::parse(bundles[0].certificate.as_ref().unwrap()).unwrap();
    let trust = TrustRoot::sigstore();
    let logs = &trust.certificate_logs;
    let issuers = trust.authorities.iter().flat_map(|a| &a.certificates);
    let (signed, others): (Vec<_>, Vec<_>) = issuers.partition(|issuer| genuine.signed_by(issuer));
    sct::written(&genuine, signed[0], logs).unwrap();
    assert!(sct::written(&genuine, others[0], logs).is_err());
    let timestamps = genuine.timestamps().unwrap().unwrap();
    assert!(timestamps.body.len() < genuine.der.len());
    // An authority of the root has none: it is not one that signs.
    let error = sct::written(signed[0], signed[0], logs).unwrap_err();
    assert!(matches!(error, AttestError::Invalid(_)), "{error}");
}

#[test]
fn lengths_are_written_as_they_are_read() {
    for length in [0, 1, 0x7f, 0x80, 0xff, 0x100, 0x1_0000] {
        let raw = der::element(der::OCTET_STRING, &vec![7; length]);
        let read = der::Reader::new(&raw).take("it").unwrap();
        assert_eq!((read.value.len(), read.raw.len()), (length, raw.len()));
    }
}
