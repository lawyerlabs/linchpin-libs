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
