use linchpin_plugin_contract::{
    App, Manifest, ManifestError,
    app::{AppManifest, AppManifestError, AppPlugin, SIGNATURE_DOMAIN, check_app_approval},
    approval::ApprovalError,
    sha256_hex,
};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/app-plugin-vectors.json")).unwrap()
}

fn bytes<const N: usize>(hex: &Value) -> [u8; N] {
    let hex = hex.as_str().unwrap();
    assert_eq!(hex.len(), N * 2);
    std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
}

fn verify(fixture: &Value, vector: &Value) -> Result<AppManifest, AppManifestError> {
    AppManifest::verify(
        vector["raw"].as_str().unwrap().as_bytes(),
        &bytes(&vector["signature"]),
        &bytes(&fixture["public_key"]),
    )
}

#[test]
fn signed_manifest_vectors() {
    let fixture = fixture();
    assert_eq!(
        fixture["signature_domain"].as_str().unwrap().as_bytes(),
        SIGNATURE_DOMAIN
    );
    for vector in fixture["vectors"].as_array().unwrap() {
        let result = match verify(&fixture, vector) {
            Ok(manifest) => {
                assert_eq!(
                    (manifest.app(), manifest.id()),
                    (AppPlugin::Draft, "linchpin.draft")
                );
                "valid".to_owned()
            }
            Err(AppManifestError::BadSignature) => "bad_signature".to_owned(),
            Err(AppManifestError::UnknownApp) => "unknown_app".to_owned(),
            Err(AppManifestError::UnsupportedSchema) => "unsupported_schema".to_owned(),
            Err(AppManifestError::InvalidFormat { .. }) => "invalid_format".to_owned(),
            Err(AppManifestError::InvalidField(field)) => format!("invalid_{field}"),
            Err(AppManifestError::TooLarge) => "too_large".to_owned(),
        };
        assert_eq!(result, vector["expected"], "{}", vector["name"]);
    }
}

#[test]
fn size_is_checked_before_the_signature() {
    assert_eq!(
        AppManifest::verify(&vec![b' '; 32 * 1024 + 1], &[0; 64], &[0; 32]),
        Err(AppManifestError::TooLarge)
    );
}

#[test]
fn an_uploaded_app_plugin_is_refused_by_name() {
    let fixture = fixture();
    let raw = fixture["vectors"][0]["raw"].as_str().unwrap();
    assert_eq!(
        Manifest::parse(raw.as_bytes()).err(),
        Some(ManifestError::AppPluginNotAllowed)
    );
}

fn external(id: &str, app: &str) -> Vec<u8> {
    json!({
        "schema": 2, "id": id, "version": "1.0.0", "label": "Research", "service": "firm-research",
        "apps": [app], "backend": {"type": "existing", "secrets": []}, "link_hosts": [],
        "pane": [{"type": "button", "label": "Find", "action": "find"}],
        "actions": [{"id": "find", "operation": "research.find", "inputs": [], "effect": "read", "result": "card/v1"}],
    })
    .to_string()
    .into_bytes()
}

#[test]
fn an_external_plugin_can_appear_in_draft_but_cannot_be_draft() {
    let manifest = Manifest::parse(&external("firm.research", "draft")).unwrap();
    assert_eq!(manifest.apps(), [App::Draft]);
    assert_eq!(
        Manifest::parse(&external("linchpin.draft", "plugins")).err(),
        Some(ManifestError::InvalidField("id"))
    );
}

#[test]
fn approval_binds_the_exact_signed_bytes() {
    let fixture = fixture();
    let vector = &fixture["vectors"][0];
    let raw = vector["raw"].as_str().unwrap().as_bytes();
    let manifest = verify(&fixture, vector).unwrap();
    let good = json!({"schema": 1, "type": "app", "package_id": "linchpin.draft", "manifest_sha256": sha256_hex(raw)});
    let check = |approval: &Value| {
        check_app_approval(&manifest, raw, &serde_json::to_vec(approval).unwrap())
    };
    assert_eq!(check(&good), Ok(()));
    for (field, value, expected) in [
        ("schema", json!(2), ApprovalError::InvalidApproval),
        ("type", json!("external"), ApprovalError::InvalidApproval),
        ("grants", json!([]), ApprovalError::InvalidApproval),
        (
            "package_id",
            json!("firm.canlii"),
            ApprovalError::PackageMismatch,
        ),
        (
            "manifest_sha256",
            json!(sha256_hex(b"other")),
            ApprovalError::PackageMismatch,
        ),
    ] {
        let mut changed = good.clone();
        changed[field] = value;
        assert_eq!(check(&changed), Err(expected), "{field}");
    }
}
