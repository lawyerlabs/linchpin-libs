use linchpin_plugin_contract::{
    App, Manifest, ManifestError,
    app::{
        AppManifest, AppManifestError, AppPlacement, AppPlugin, SIGNATURE_DOMAIN,
        check_app_approval,
    },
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
                assert_eq!(manifest.placement(), AppPlacement::Main);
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
fn external_plugins_cannot_claim_reserved_app_identities() {
    let manifest = Manifest::parse(&external("firm.research", "draft")).unwrap();
    assert_eq!(manifest.apps(), [App::Draft]);
    assert!(Manifest::parse(&external("firm.research", "assistant")).is_err());
    for id in ["linchpin.draft", "linchpin.assistant"] {
        assert_eq!(
            Manifest::parse(&external(id, "plugins")).err(),
            Some(ManifestError::InvalidField("id"))
        );
    }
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

#[test]
fn signed_assistant_identity_fixes_placement_and_requires_exact_approval() {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let key = Ed25519KeyPair::from_seed_unchecked(&[11; 32]).unwrap();
    let public_key = key.public_key().as_ref().try_into().unwrap();
    let verify_assistant = |raw: &[u8]| {
        let signing_input = [SIGNATURE_DOMAIN, raw].concat();
        let signature = key.sign(&signing_input);
        AppManifest::verify(raw, signature.as_ref().try_into().unwrap(), public_key)
    };
    let mut package = json!({"schema":2,"type":"app","id":"linchpin.assistant","version":"1.0.0","label":"Assistant","app":"assistant"});
    let raw = serde_json::to_vec(&package).unwrap();
    let manifest = verify_assistant(&raw).unwrap();
    assert_eq!(manifest.app(), AppPlugin::Assistant);
    assert_eq!(manifest.id(), "linchpin.assistant");
    assert_eq!(manifest.placement(), AppPlacement::RightPanel);
    assert_eq!(
        AppPlugin::from_package_id(manifest.id()),
        Some(AppPlugin::Assistant)
    );
    assert_eq!(
        Manifest::parse(&raw).err(),
        Some(ManifestError::AppPluginNotAllowed)
    );

    let approval = |bytes: &[u8]| {
        serde_json::to_vec(&json!({
            "schema":1,"type":"app","package_id":"linchpin.assistant","manifest_sha256":sha256_hex(bytes)
        })).unwrap()
    };
    assert!(check_app_approval(&manifest, &raw, &approval(&raw)).is_ok());
    assert_eq!(
        check_app_approval(&manifest, &raw, b""),
        Err(ApprovalError::InvalidApproval)
    );

    package["version"] = json!("1.0.1");
    let newer = serde_json::to_vec(&package).unwrap();
    let newer_manifest = verify_assistant(&newer).unwrap();
    assert_eq!(
        check_app_approval(&newer_manifest, &newer, &approval(&raw)),
        Err(ApprovalError::PackageMismatch)
    );
    assert_eq!(
        check_app_approval(&newer_manifest, &raw, &approval(&raw)),
        Err(ApprovalError::PackageMismatch)
    );
    let signature = key.sign(&[SIGNATURE_DOMAIN, raw.as_slice()].concat());
    assert_eq!(
        AppManifest::verify(&newer, signature.as_ref().try_into().unwrap(), public_key),
        Err(AppManifestError::BadSignature)
    );

    package["id"] = json!("linchpin.draft");
    assert_eq!(
        verify_assistant(&serde_json::to_vec(&package).unwrap()),
        Err(AppManifestError::InvalidField("id"))
    );
    package["id"] = json!("linchpin.assistant");
    package["placement"] = json!("main");
    assert!(matches!(
        verify_assistant(&serde_json::to_vec(&package).unwrap()),
        Err(AppManifestError::InvalidFormat { .. })
    ));
}

/// The shared vectors have one valid app. This one signs its own manifests with a test key.
#[test]
fn each_app_is_known_with_its_own_id() {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let key = Ed25519KeyPair::from_seed_unchecked(&[0x46; 32]).unwrap();
    let public: [u8; 32] = key.public_key().as_ref().try_into().unwrap();
    let verify = |id: &str, app: &str| {
        let raw = json!({"schema": 2, "type": "app", "id": id, "version": "1.0.0", "label": "Finance", "app": app})
            .to_string();
        let signature = key.sign(&[SIGNATURE_DOMAIN, raw.as_bytes()].concat());
        AppManifest::verify(
            raw.as_bytes(),
            &signature.as_ref().try_into().unwrap(),
            &public,
        )
    };
    for (app, name, id) in [
        (AppPlugin::Finance, "finance", "linchpin.finance"),
        (AppPlugin::Time, "time", "linchpin.time"),
        (AppPlugin::Practice, "practice", "linchpin.practice"),
    ] {
        let manifest = verify(id, name).unwrap();
        assert_eq!((manifest.app(), manifest.id()), (app, id));
        assert_eq!(manifest.placement(), AppPlacement::Main);
        assert_eq!(
            verify("linchpin.draft", name).err(),
            Some(AppManifestError::InvalidField("id"))
        );
        assert_eq!(
            Manifest::parse(&external(id, "plugins")).err(),
            Some(ManifestError::InvalidField("id"))
        );
    }
}
