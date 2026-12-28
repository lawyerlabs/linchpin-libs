use linchpin_plugin_contract::approval::{ApprovalError, check_approval};
use serde_json::Value;

#[test]
fn approved_binding_vectors() {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/approval-vectors.json")).unwrap();
    for vector in fixture["vectors"].as_array().unwrap() {
        let raw = vector["manifest_raw"].as_str().unwrap_or_else(|| {
            fixture["manifests"][vector["manifest"].as_str().unwrap()]
                .as_str()
                .unwrap()
        });
        let reference =
            &fixture["reference_approvals"][vector["reference_approval"].as_str().unwrap()];
        let destination = reference["backend"]["destination"].as_str();
        let result = check_approval(
            raw.as_bytes(),
            &serde_json::to_vec(&vector["approval"]).unwrap(),
            destination,
        );
        let expected = match vector["reason"].as_str().unwrap() {
            "exact_bound_fields_match" => None,
            "manifest_digest_mismatch" | "package_id_mismatch" => {
                Some(ApprovalError::PackageMismatch)
            }
            "destination_mismatch" | "destination_not_https" | "image_digest_mismatch" => {
                Some(ApprovalError::BackendMismatch)
            }
            "operation_mismatch" | "action_mismatch" | "effect_mismatch" | "inputs_mismatch" => {
                Some(ApprovalError::ActionMismatch)
            }
            "key_ids_mismatch" => Some(ApprovalError::KeysMismatch),
            "egress_mismatch" | "link_hosts_mismatch" | "wildcard_host" => {
                Some(ApprovalError::HostsMismatch)
            }
            unknown => panic!("unrecognised approval vector reason: {unknown}"),
        };
        assert_eq!(result.err(), expected, "{}", vector["name"]);
    }
}

/// The `non_https_destination_invalid` vector also differs from the configured
/// destination. Here both sides agree, so only the URL checks can reject it.
#[test]
fn a_matching_destination_must_be_a_plain_https_url() {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/approval-vectors.json")).unwrap();
    let raw = fixture["manifests"]["existing_read"].as_str().unwrap();
    let check = |destination: &str| {
        let mut approval = fixture["reference_approvals"]["existing_read"].clone();
        approval["backend"]["destination"] = destination.into();
        check_approval(
            raw.as_bytes(),
            &serde_json::to_vec(&approval).unwrap(),
            Some(destination),
        )
        .err()
    };
    assert_eq!(check("https://canlii.firm.example/v1"), None);
    for destination in [
        "http://canlii.firm.example/v1",
        "https://user@canlii.firm.example/v1",
        "https://:password@canlii.firm.example/v1",
        "https://canlii.firm.example/v1#fragment",
        "canlii.firm.example/v1",
    ] {
        assert_eq!(
            check(destination),
            Some(ApprovalError::BackendMismatch),
            "{destination}"
        );
    }
}
