use linchpin_plugin_contract::{Manifest, ManifestError};
use serde_json::Value;

#[test]
fn approved_manifest_vectors() {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/manifest-schema2-vectors.json")).unwrap();
    let vectors = fixture["vectors"].as_array().unwrap();
    for vector in vectors {
        let result = Manifest::parse(vector["raw"].as_str().unwrap().as_bytes());
        assert_manifest_result(vector, result);
    }
    for probe in fixture["size_probes"].as_array().unwrap() {
        let base = vectors.iter().find(|x| x["name"] == probe["base"]).unwrap();
        let mut raw = base["raw"].as_str().unwrap().as_bytes().to_vec();
        raw.resize(
            raw.len() + probe["append_ascii_spaces"].as_u64().unwrap() as usize,
            b' ',
        );
        let result = Manifest::parse(&raw);
        assert_manifest_result(probe, result);
    }
}

fn assert_manifest_result(vector: &Value, result: Result<Manifest, ManifestError>) {
    use ManifestError::*;
    let matches = match vector["reason"].as_str() {
        None => vector["expected"] == "valid" && result.is_ok(),
        Some("unsupported_schema_no_fallback") => {
            result.is_err_and(|error| error == UnsupportedSchema)
        }
        Some("manifest_exceeds_32_kib") => result.is_err_and(|error| error == TooLarge),
        Some("empty_apps") => result.is_err_and(|error| error == InvalidField("apps")),
        Some("image_not_digest_pinned" | "wildcard_host" | "egress_not_exact_hostname")
            if vector["name"] != "wildcard_link_host" =>
        {
            result.is_err_and(|error| error == InvalidField("backend"))
        }
        Some("wildcard_host") => result.is_err_and(|error| error == InvalidField("link_hosts")),
        Some("undeclared_input") => {
            result.is_err_and(|error| error == InvalidField("actions.inputs"))
        }
        Some(
            "unknown_field"
            | "duplicate_field"
            | "unknown_app"
            | "existing_backend_url_not_allowed"
            | "missing_port"
            | "missing_secrets"
            | "missing_link_hosts"
            | "effect_not_read_or_write",
        ) => matches!(result, Err(InvalidFormat { .. })),
        reason => panic!("unrecognised manifest vector reason: {reason:?}"),
    };
    assert!(
        matches,
        "{}: did not return the error category for {}",
        vector["name"], vector["reason"]
    );
}
