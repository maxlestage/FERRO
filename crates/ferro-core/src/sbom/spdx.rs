//! SPDX 2.3, in JSON. What is not known is `NOASSERTION`, the word of the standard for
//! it; `NONE` says that there is nothing.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::{Component, Inventory, Kind, Told, identifier, license};

const DOCUMENT: &str = "SPDXRef-DOCUMENT";
const UNKNOWN: &str = "NOASSERTION";
const NAME: &str = "packages-installed-with-ferro";
const TOOL: &str = "Tool: ferro-";

const LIMITS: &str = "The packages are those installed with FERRO, one by one: what each was \
    itself made of (libraries compiled into a program, files) is not listed, and the \
    libraries of the system are not either. The licences are those declared, not checked. \
    NOASSERTION: not known.";

/// Whether `document` is one of ours.
pub fn is_ours(document: &Value) -> bool {
    let creators = (document.get("creationInfo")).and_then(|info| info.get("creators")?.as_array());
    let mut creators = creators.into_iter().flatten().filter_map(Value::as_str);
    document.get("spdxVersion").is_some() && creators.any(|who| who.starts_with(TOOL))
}

fn id(component: &Component) -> String {
    format!("SPDXRef-{}", component.id)
}

fn package(c: &Component) -> Value {
    let mut package = Map::new();
    let mut put = |key: &str, value: Value| {
        package.insert(key.to_owned(), value);
    };
    put("SPDXID", json!(id(c)));
    put("name", json!(c.name));
    if let Some(version) = &c.version {
        put("versionInfo", json!(version));
    }
    put(
        "downloadLocation",
        json!(c.url.as_deref().unwrap_or(UNKNOWN)),
    );
    put("filesAnalyzed", json!(false));
    if let Some(sha256) = &c.sha256 {
        let sum = json!({ "algorithm": "SHA256", "checksumValue": sha256 });
        put("checksums", json!([sum]));
    }
    let declared = c.license.as_deref().map(|text| {
        license::expression(text)
            .ok_or_else(|| format!("Declared as \"{text}\", which is not an expression of SPDX."))
    });
    if let Some(Err(comment)) = &declared {
        put("licenseComments", json!(comment));
    }
    let declared = declared.and_then(Result::ok);
    put(
        "licenseDeclared",
        json!(declared.as_deref().unwrap_or(UNKNOWN)),
    );
    // FERRO draws no conclusion from what it did not read.
    put("licenseConcluded", json!(UNKNOWN));
    put("copyrightText", json!(UNKNOWN));
    let supplier = c.supplier.map(|name| format!("Organization: {name}"));
    put("supplier", json!(supplier.as_deref().unwrap_or(UNKNOWN)));
    put("homepage", json!(c.homepage.as_deref().unwrap_or(UNKNOWN)));
    if let Some(description) = &c.description {
        put("description", json!(description));
    }
    if c.application {
        put("primaryPackagePurpose", json!("APPLICATION"));
    }
    if let Some(purl) = &c.purl {
        let purl = json!({
            "referenceCategory": "PACKAGE-MANAGER",
            "referenceType": "purl",
            "referenceLocator": purl,
        });
        put("externalRefs", json!([purl]));
    }
    let mut story = c.story();
    if let Some(repository) = &c.repository {
        story.push_str(&format!(" Repository of its sources: {repository}."));
    }
    put("sourceInfo", json!(story));
    let asked = match c.asked {
        Some(true) => "asked for by name",
        Some(false) => "installed because another package needs it, or did",
        None => "whose record does not say if it was asked for",
    };
    let kind = c.kind.title();
    let kind = format!("{}{}", kind[..1].to_uppercase(), &kind[1..]);
    put("comment", json!(format!("{kind}, {asked}.")));
    Value::Object(package)
}

fn relationships(inventory: &Inventory) -> Vec<Value> {
    let relation = |from: &str, kind: &str, to: &str| json!({ "spdxElementId": from, "relationshipType": kind, "relatedSpdxElement": to });
    let components = &inventory.components;
    let mut all: Vec<Value> = (inventory.tops.iter())
        .map(|i| relation(DOCUMENT, "DESCRIBES", &id(&components[*i])))
        .collect();
    if components.is_empty() {
        all.push(relation(DOCUMENT, "DESCRIBES", "NONE"));
    }
    for c in components {
        let from = id(c);
        let doubt = match c.told {
            Told::Direct | Told::Unknown => None,
            Told::All => Some("As far as an old record tells: see sourceInfo."),
            Told::Published => Some("Not recorded: from the catalog of Homebrew, see sourceInfo."),
        };
        for i in &c.needs {
            let mut need = relation(&from, "DEPENDS_ON", &id(&components[*i]));
            if let Some(doubt) = doubt {
                need["comment"] = json!(doubt);
            }
            all.push(need);
        }
        if !c.missing.is_empty() {
            let mut missing = relation(&from, "DEPENDS_ON", UNKNOWN);
            missing["comment"] = json!(format!(
                "It also needs {}, which is not installed.",
                c.missing.join(", ")
            ));
            all.push(missing);
        } else if c.told != Told::Direct {
            all.push(relation(&from, "DEPENDS_ON", UNKNOWN));
        } else if c.needs.is_empty() {
            all.push(relation(&from, "DEPENDS_ON", "NONE"));
        }
    }
    all
}

/// The licences that are not of the list of SPDX must be described in the document.
fn own_licenses(components: &[Component]) -> Vec<Value> {
    let declared = components.iter().filter_map(|c| c.license.as_deref());
    let expressions: Vec<String> = declared.filter_map(license::expression).collect();
    let own: BTreeSet<&str> = expressions.iter().flat_map(|e| license::own(e)).collect();
    let describe = |id: &str| {
        let text = match id {
            "LicenseRef-Homebrew-public-domain" => {
                "In the public domain, as the formula of Homebrew says: there is no text of a \
                 licence."
            }
            _ => "The text is not known: the formula of the package gives only this name.",
        };
        json!({ "licenseId": id, "extractedText": text })
    };
    own.into_iter().map(describe).collect()
}

pub fn document(inventory: &Inventory) -> Value {
    let formulas = (inventory.components.iter()).any(|c| c.kind != Kind::Ferro);
    let mut comment = LIMITS.to_owned();
    if formulas {
        comment.push_str(" The packages of Homebrew are described from their own files.");
    }
    if let Some(lacks) = inventory.lacks {
        comment = format!("{lacks} {comment}");
    }
    let mut document = json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": DOCUMENT,
        "name": NAME,
        "documentNamespace": "",
        "creationInfo": {
            "created": inventory.created,
            "creators": [format!("{TOOL}{}", crate::VERSION)],
            "licenseListVersion": license::LIST_VERSION,
        },
        "comment": format!("Installed on {}. {comment}", inventory.platform),
        "packages": inventory.components.iter().map(package).collect::<Vec<_>>(),
        "relationships": relationships(inventory),
    });
    let own = own_licenses(&inventory.components);
    if !own.is_empty() {
        document["hasExtractedLicensingInfos"] = json!(own);
    }
    // The place the standard has for the documents of those who publish none.
    let namespace = format!("https://spdx.org/spdxdocs/{NAME}-{}", identifier(&document));
    document["documentNamespace"] = json!(namespace);
    document
}
