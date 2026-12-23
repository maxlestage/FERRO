//! CycloneDX 1.6, in JSON. What is not known is left out, or said in `compositions`,
//! where the standard has a word for it.

use serde_json::{Map, Value, json};

use super::{Component, Inventory, Proof, identifier, license};

const TOOL: &str = "ferro";
const ROOT: &str = "installed";

/// Whether `document` is one of ours.
pub fn is_ours(document: &Value) -> bool {
    let tools = document.pointer("/metadata/tools/components");
    let mut tools = tools.and_then(Value::as_array).into_iter().flatten();
    document.get("bomFormat").and_then(Value::as_str) == Some("CycloneDX")
        && tools.any(|tool| tool.get("name").and_then(Value::as_str) == Some(TOOL))
}

fn property(name: &str, value: &str) -> Value {
    json!({ "name": format!("ferro:{name}"), "value": value })
}

fn hashes(sha256: Option<&String>) -> Option<Value> {
    sha256.map(|sha256| json!([{ "alg": "SHA-256", "content": sha256 }]))
}

fn reference(kind: &str, url: &str, sha256: Option<&String>) -> Value {
    let mut reference = json!({ "type": kind, "url": url });
    if let Some(hashes) = hashes(sha256) {
        reference["hashes"] = hashes;
    }
    reference
}

fn component(c: &Component) -> Value {
    let mut component = Map::new();
    let mut put = |key: &str, value: Value| {
        component.insert(key.to_owned(), value);
    };
    // The type the standard asks for when no other is known to be right.
    put("type", json!("application"));
    put("bom-ref", json!(c.id));
    put("name", json!(c.name));
    if let Some(version) = &c.version {
        put("version", json!(version));
    }
    if let Some(description) = &c.description {
        put("description", json!(description));
    }
    if let Some(name) = c.supplier {
        put("supplier", json!({ "name": name }));
    }
    if let Some(purl) = &c.purl {
        put("purl", json!(purl));
    }
    if let Some(text) = &c.license {
        let license = match license::expression(text) {
            Some(expression) => json!({ "expression": expression, "acknowledgement": "declared" }),
            None => json!({ "license": { "name": text, "acknowledgement": "declared" } }),
        };
        put("licenses", json!([license]));
    }
    // The digest of sources is not that of what was built from them.
    if let Some(hashes) = hashes(c.sha256.as_ref()).filter(|_| !c.built) {
        put("hashes", hashes);
    }
    let mut references = Vec::new();
    if let Some(url) = &c.url {
        let kind = match c.built {
            true => "source-distribution",
            false => "distribution",
        };
        references.push(reference(kind, url, c.sha256.as_ref()));
    }
    if let Some(source) = &c.source {
        references.push(reference(
            "source-distribution",
            &source.url,
            source.sha256.as_ref(),
        ));
    }
    if let Some(homepage) = &c.homepage {
        references.push(reference("website", homepage, None));
    }
    if let Some(repository) = &c.repository {
        references.push(reference("vcs", repository, None));
    }
    if !references.is_empty() {
        put("externalReferences", json!(references));
    }
    let mut pedigree = json!({ "notes": c.story() });
    if !c.patches.is_empty() {
        let patches = c.patches.iter();
        let patches = patches.map(|p| json!({ "type": "unofficial", "diff": { "url": p.url } }));
        pedigree["patches"] = patches.collect();
    }
    put("pedigree", pedigree);
    let yes = |value: bool| if value { "true" } else { "false" };
    let mut properties = vec![
        property("kind", c.kind.title()),
        property("asked-for", yes(c.asked)),
        property("built-on-the-machine", yes(c.built)),
        property("sha256-verified", yes(c.proof == Proof::Verified)),
    ];
    if !c.missing.is_empty() {
        properties.push(property("needs-not-installed", &c.missing.join(", ")));
    }
    put("properties", json!(properties));
    Value::Object(component)
}

/// The names of the components `wanted`.
fn those(components: &[Component], wanted: fn(&Component) -> bool) -> Vec<&str> {
    let found = components.iter().filter(|c| wanted(c));
    found.map(|c| c.id.as_str()).collect()
}

pub fn document(inventory: &Inventory) -> Value {
    let components = &inventory.components;
    let ids = |places: &[usize]| -> Vec<&str> {
        let found = places.iter().map(|i| components[*i].id.as_str());
        found.collect()
    };
    let mut dependencies = vec![json!({ "ref": ROOT, "dependsOn": ids(&inventory.tops) })];
    // One that needs nothing is there; one whose needs are not known is not.
    dependencies.extend(components.iter().filter_map(|c| {
        let needs = c.needs.as_ref()?;
        Some(json!({ "ref": c.id, "dependsOn": ids(needs) }))
    }));
    let compositions: Vec<Value> = [
        // What each is itself made of.
        ("unknown", "assemblies", those(components, |_| true)),
        (
            "unknown",
            "dependencies",
            those(components, |c| c.needs.is_none()),
        ),
        (
            "incomplete",
            "dependencies",
            those(components, |c| !c.missing.is_empty()),
        ),
    ]
    .into_iter()
    .filter(|(_, _, ids)| !ids.is_empty())
    .map(|(aggregate, of, ids)| json!({ "aggregate": aggregate, of: ids }))
    .collect();
    let mut document = json!({
        "$schema": "http://cyclonedx.org/schema/bom-1.6.schema.json",
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "serialNumber": "",
        "version": 1,
        "metadata": {
            "timestamp": inventory.created,
            "lifecycles": [{ "phase": "operations" }],
            "tools": { "components": [{
                "type": "application",
                "name": TOOL,
                "version": crate::VERSION,
            }] },
            "component": {
                "type": "platform",
                "bom-ref": ROOT,
                "name": "packages-installed-with-ferro",
            },
            "properties": [property("platform", &inventory.platform)],
        },
        "components": components.iter().map(component).collect::<Vec<_>>(),
        "dependencies": dependencies,
        "compositions": compositions,
    });
    document["serialNumber"] = json!(format!("urn:uuid:{}", identifier(&document)));
    document
}
