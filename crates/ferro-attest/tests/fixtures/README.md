# Fixtures

Real attestations, as their registries serve them, to test the verification against
what projects actually publish:

| File | From |
|---|---|
| `npm-sigstore-5.0.1.json` | `https://registry.npmjs.org/-/npm/v1/attestations/sigstore@5.0.1` |
| `npm-sigstore-3.0.0.json` | `https://registry.npmjs.org/-/npm/v1/attestations/sigstore@3.0.0` (older bundles: a certificate chain, `intoto` log entries) |
| `pypi-sigstore-4.6.0.tar.gz.json` | `https://pypi.org/integrity/sigstore/4.6.0/sigstore-4.6.0.tar.gz/provenance` |
| `sigstore-5.0.1.tgz` | `https://registry.npmjs.org/sigstore/-/sigstore-5.0.1.tgz` (Apache-2.0, sigstore-js; its licence is inside) |
| `ferro-linux-x86_64.tar.gz.sigstore.json` | `https://maxlestage.github.io/FERRO/dl/ferro-linux-x86_64.tar.gz.sigstore.json`, on 2026-12-23 (FERRO 0.39.0, signed by its CI) |

`../../src/trusted_root.json` is the `trusted_root.json` of Sigstore's public instance,
from `github.com/sigstore/root-signing` (`targets/trusted_root.json`), fetched on
2026-11-29.
